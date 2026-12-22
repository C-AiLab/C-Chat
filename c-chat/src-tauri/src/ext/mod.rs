//! v2 extension registry (card 2): one folder = one extension, one manifest.
//!
//! The registry is a *view over the filesystem*, not a database of truth:
//! dropping `<data root>/extensions/<id>/` in place is enough to make an
//! extension appear (disabled), and removing it makes it disappear. The
//! `plugins` table holds only the two things the user decides — enabled or
//! not, and the state of each permission — plus a fault note when the package
//! on disk does not parse.
//!
//! Why the old `plugins` / `plugin_grants` tables instead of new ones:
//! migration 007 created them for exactly this content, and reusing them
//! means **zero migrations** and no duplicate schema to keep in sync.
//!
//! Zero state machine: there is no "enter extension mode". `enabled` only
//! decides whether the declared views render inside their containers.

pub mod manifest;
pub mod runtime;
pub mod sandbox;
pub mod serve;
pub mod storage;
/// The door users actually walk through: install from a zip (card 7).
pub mod install;
/// The realtime band: rooms, frames, presence (card 8).
pub mod channel;
pub mod chat;
/// Developer tools: the view's own log, and "save → see" fingerprints (card 13).
pub mod dev;
/// The one way out: allowlisted outbound HTTP through the host (card 18).
pub mod net;
/// The installer's judgement, readable from a shell (card 20):
/// `c-chat --validate-extension <folder>`.
pub mod check;
/// One desktop notice, no payload back (card 21).
pub mod notify;
/// The system clipboard, taken back after a minute (card 22).
pub mod clipboard;
/// Files the user picked in a dialog, by handle (card 23).
pub mod files;
/// Folders the user handed over, by alias (card 25).
pub mod folders;
pub mod messages;
/// Screen capture and input injection for remote collaboration (L4, always
/// re-confirmed per session, host-owned stop bar and audit).
pub mod desktop;

/// Adversarial corpus for the whole platform (attack cases, not features).
#[cfg(test)]
mod corpus;
/// Data-driven run of vendored public corpora against the same surface.
#[cfg(test)]
mod corpus_published;

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use tauri::Emitter;

use crate::db::Database;
use crate::permissions::{
    asks_every_time, default_state as layered_default, dev_editable, layer_of, risk_of,
    scope_kind, PermissionState, ScopeKind, HOST_VERSION,
};
use manifest::{parse_host_entry, Manifest, MANIFEST_FILE};

/// Global extension root (shared by every account, like the old plugin root).
pub fn extensions_root() -> PathBuf {
    crate::data_dir_root().join("extensions")
}

/// Folder of one package under the global root. No validation beyond "must
/// look like an id": every consumer already re-checks the manifest and the
/// user's switch, and this path is never joined with user input beyond the id.
pub fn extension_dir(id: &str) -> PathBuf {
    extensions_root().join(id)
}

// ---------------------------------------------------------------------------
// Types handed to the frontend
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct ViewInfo {
    pub id: String,
    pub title: String,
    pub container: String,
    pub entry: String,
    pub description: String,
    /// Absolute `ccasset` URL — the host owns URL construction so the
    /// frontend never has to know which platform spelling is in play.
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PermissionInfo {
    pub name: String,
    /// Static code-side grading — never from the manifest.
    pub risk: String,
    pub state: String,
    /// Which rung of the radius ladder this permission sits on (`l1` … `l4`),
    /// so the UI can group and explain instead of printing four unrelated
    /// switch rows. `None` only for a name the ladder does not know.
    pub layer: Option<String>,
    /// What a fresh grant of this permission starts as — the host's policy,
    /// shown so "why is this already allowed?" has an on-screen answer.
    pub default_state: String,
    /// Whether this door can be held at `restricted`, i.e. whether it has a
    /// unit (a host, a conversation) the user can circle. The card offers the
    /// third state only where the backend will honour it.
    pub can_restrict: bool,
    /// The circle attached to this grant: hosts (`https://api.example.com`) or
    /// conversation ids. Empty for a door that is not restricted.
    pub scopes: Vec<String>,
    /// `true` when an `ask` here means "ask before every call".
    ///
    /// Behaviour doors act on something outside the package, so the question
    /// has a moment to happen at. Host-chrome doors do not: a panel either
    /// exists or it does not, so those rows are green or red and the card must
    /// not offer a third colour there.
    pub each_time: bool,
    /// `true` when developer mode is currently turning this door's `ask` into a
    /// local allow (`state` stays what the user chose; the switch turns this
    /// flag off again). Only ever set for doors in `permissions::DEV_EDITABLE`.
    pub dev_override: bool,
}

/// 卡 G：一个贡献点，宿主侧的样子。`url` 由宿主拼，`reachable` 说实话：
/// 包没开、门没给，chip 就不该出现（而不是出现了点开一片空白）。
#[derive(Debug, Clone, Serialize)]
pub struct ContributionInfo {
    pub slot: String,
    pub view: String,
    pub title: String,
    pub url: String,
    pub reachable: bool,
    /// `not-enabled` | `needs-grant` | ""
    pub blocked: String,
}

/// 卡 F 修正：一个包对宿主偏好的建议。它不是设置项，也不是要求 —— 宿主只在
/// 设置页把它印在开关旁边，点不点、开不开都由用户自己决定。
#[derive(Debug, Clone, Serialize)]
pub struct RecommendationInfo {
    /// `close_to_tray`
    pub key: String,
    /// 一句话理由，已截到一行放得下的长度。
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandInfo {
    pub id: String,
    pub title: String,
    pub description: String,
}

/// The wasm half of an extension, as the settings page needs to show it.
#[derive(Debug, Clone, Serialize)]
pub struct LogicInfo {
    pub entry: String,
    pub events: Vec<String>,
    pub commands: Vec<CommandInfo>,
}

/// One line of the room registry (card 14).
///
/// The manifest declares rooms; this is what the host publishes about them.
/// `reachable` is the honest part: a room exists only if the package is enabled
/// *and* the user opened the network door — otherwise the room is a promise, not
/// a place.
#[derive(Debug, Clone, Serialize)]
pub struct RoomInfo {
    pub id: String,
    /// What to print. Falls back to `id` when the package gave no title.
    pub title: String,
    /// Seats the host will honour (manifest `max`, or the default).
    pub seats: u16,
    /// `true` when the package says it declared this room as a full object,
    /// i.e. it also supplied a title and/or a seat count — used only for display.
    pub detailed: bool,
    /// Whether this room can actually be opened right now.
    pub reachable: bool,
    /// Why not, when `reachable` is false. Empty otherwise.
    pub blocked: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandEntry {
    /// Bare name, as typed after the `/`.
    pub id: String,
    /// What the composer shows: `/echo`.
    pub trigger: String,
    /// Composer label; falls back to `id` when the package gave none.
    pub title: String,
    pub description: String,
    /// Whether the command can run right now (the package is enabled).
    pub reachable: bool,
    /// Why not, when `reachable` is false. Empty otherwise.
    pub blocked: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThemeInfo {
    /// Preset slug inside the package (`default` for a legacy single theme).
    pub id: String,
    /// Chip label: the declared name, or the extension's own name.
    pub name: String,
    /// Normalised `#rrggbb`, for the swatch the card draws.
    pub primary: String,
    pub accent: String,
    /// `47 109 246` — already in the triplet form the stylesheet wants, so the
    /// frontend never has to know that the variables are space-separated.
    pub primary_rgb: String,
    pub accent_rgb: String,
    /// Neutral palette, when the preset declared `surface` + `ink`. Empty
    /// strings for a plain two-colour pack. Everything else here is derived
    /// by the host from that pair so contrast stays in host hands.
    pub surface: String,
    pub surface_rgb: String,
    pub surface_alt_rgb: String,
    pub ink: String,
    pub ink_rgb: String,
    pub text_secondary_rgb: String,
    pub border_rgb: String,
    /// True when the preset's own surface is dark (the host flips `dark`).
    pub dark: bool,
    /// `""` | `stars` | `meteor` — a closed vocabulary the host paints.
    pub backdrop: String,
    /// Whether the pack can be worn right now (the package is enabled and
    /// `ui:theme` is granted).
    pub reachable: bool,
    /// Why not, when `reachable` is false. Empty otherwise.
    pub blocked: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HttpInfo {
    /// The allowlist, spelled the way the host matched it (`https://a.example`).
    pub hosts: Vec<String>,
    /// Whether a request would be attempted right now.
    pub reachable: bool,
    /// `not-enabled` | `needs-grant` | "" — the one thing missing.
    pub blocked: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtensionEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    /// SPDX-ish label from the manifest; empty when the package names none.
    pub license: String,
    /// Whether `<package>/LICENSE` really exists — the field above is a claim,
    /// this is the paper.
    pub license_file: bool,
    /// `README.md`, trimmed for display. Empty when the package ships none.
    pub readme: String,
    /// `enabled` | `disabled` | `fault`
    pub state: String,
    /// Empty unless `state == "fault"`: the user-facing reason.
    pub fault_note: String,
    pub views: Vec<ViewInfo>,
    pub permissions: Vec<PermissionInfo>,
    /// 卡 G：这个包往宿主界面上放的入口。
    pub contributions: Vec<ContributionInfo>,
    /// 卡 F 修正：这个包对宿主偏好的建议。只有本宿主认得的 key 会出现在这里，
    /// 而且只在包启用时 —— 一个关着的包没有立场要求你常驻。
    pub recommendations: Vec<RecommendationInfo>,
    /// Present only when the package ships a wasm logic module.
    pub logic: Option<LogicInfo>,
    /// Rooms the package declared for the realtime band (empty = no channel).
    pub realtime: Vec<String>,
    /// The same rooms as registry entries: title, seats, and whether the door
    /// is actually open. `realtime` stays for compatibility.
    pub rooms: Vec<RoomInfo>,
    /// Slash commands the package offers, with the trigger it is typed as and
    /// whether it would run right now (card 15).
    pub commands: Vec<CommandEntry>,
    /// The theme presets this package ships (card 16). Empty when it ships none.
    pub themes: Vec<ThemeInfo>,
    /// The outbound hosts it declared, if any (card 18).
    pub http: Option<HttpInfo>,
    /// Host services live for this package under the user's current grants
    /// (`storage`, `realtime`). Empty means "call nothing, the door is shut".
    pub services: Vec<String>,
    /// The host's whole ladder, so the card can show what exists beyond what
    /// this package asked for. Declared rows are switches; the rest are facts.
    pub catalog: Vec<crate::permissions::CatalogRow>,
}

impl ExtensionEntry {
    fn fault(id: &str, note: String) -> Self {
        ExtensionEntry {
            id: id.to_string(),
            name: id.to_string(),
            version: String::new(),
            description: String::new(),
            author: String::new(),
            license: String::new(),
            license_file: false,
            readme: String::new(),
            state: "fault".into(),
            fault_note: note,
            views: Vec::new(),
            permissions: Vec::new(),
            contributions: Vec::new(),
            recommendations: Vec::new(),
            logic: None,
            realtime: Vec::new(),
            rooms: Vec::new(),
            commands: Vec::new(),
            themes: Vec::new(),
            http: None,
            services: Vec::new(),
            catalog: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Scan
// ---------------------------------------------------------------------------

/// Index the global root and merge it with the user's stored decisions.
pub fn scan(db: &Database) -> Vec<ExtensionEntry> {
    scan_at(db, &extensions_root())
}

/// Same as [`scan`], against an explicit root (tests, and the future
/// `open folder` affordance that lets a user point at a side load).
pub fn scan_at(db: &Database, root: &Path) -> Vec<ExtensionEntry> {
    let mut out = Vec::new();
    if std::fs::create_dir_all(root).is_err() {
        return out;
    }
    let Ok(read) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let folder = entry.file_name().to_string_lossy().to_string();
        if folder.starts_with('.') || folder.starts_with('_') {
            // Dot folders and `_archived` are not extensions.
            continue;
        }
        out.push(index_one(db, &path, &folder));
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn index_one(db: &Database, dir: &Path, folder: &str) -> ExtensionEntry {
    let (manifest, raw_json) = match std::fs::read(dir.join(MANIFEST_FILE)) {
        Ok(bytes) => match Manifest::parse(&bytes) {
            Ok(m) => {
                let raw = String::from_utf8_lossy(&bytes).to_string();
                (Ok(m), raw)
            }
            Err(e) => (Err(e), String::new()),
        },
        Err(e) => (Err(format!("can't read {MANIFEST_FILE}: {e}")), String::new()),
    };

    let manifest = match manifest {
        Ok(m) => {
            if m.id != folder {
                return record_fault(
                    db,
                    folder,
                    dir,
                    format!("folder name `{folder}` does not match manifest id `{}`", m.id),
                );
            }
            let missing = m.missing_entries(dir);
            if !missing.is_empty() {
                let list = missing
                    .iter()
                    .map(|(id, entry)| format!("view `{id}` -> `{entry}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                return record_fault(db, folder, dir, format!("missing view entry file: {list}"));
            }
            if let Some(entry) = m.missing_logic(dir) {
                return record_fault(
                    db,
                    folder,
                    dir,
                    format!("logic module `{entry}` is declared but not in the package"),
                );
            }
            m
        }
        Err(e) => return record_fault(db, folder, dir, e),
    };

    if let Err(e) = persist_manifest(db, &manifest, &raw_json, dir) {
        return record_fault(db, folder, dir, format!("registry write failed: {e}"));
    }
    // A package installed from a zip carries a content fingerprint. If the
    // files changed since then, say so — but never flip the user's switch for
    // them: updating an extension on purpose is not an attack.
    let note = install::verify_fingerprint(db, &manifest.id, dir).unwrap_or_default();
    if !note.is_empty() {
        let _ = db.execute(
            "UPDATE plugins SET fault_note = ?2 WHERE id = ?1",
            rusqlite::params![manifest.id, note],
        );
    }
    build_entry(db, dir, &manifest, note)
}

fn record_fault(db: &Database, folder: &str, dir: &Path, note: String) -> ExtensionEntry {
    // Fail closed: a package that no longer parses is disabled, never left
    // running on a stale row.
    channel::close_all(folder);
    let dir_str = dir.display().to_string();
    let _ = db.execute(
        "INSERT INTO plugins (id, version, manifest_json, dir, state, tier, ext_kind, fault_note)
         VALUES (?1, '', '{}', ?2, 'disabled', 1, 'extension', ?3)
         ON CONFLICT(id) DO UPDATE SET
             dir = excluded.dir,
             state = 'disabled',
             tier = 1,
             ext_kind = 'extension',
             fault_note = excluded.fault_note",
        rusqlite::params![folder, dir_str, note],
    );
    ExtensionEntry::fault(folder, note)
}

fn persist_manifest(
    db: &Database,
    manifest: &Manifest,
    raw_json: &str,
    dir: &Path,
) -> Result<(), String> {
    let dir_str = dir.display().to_string();
    // Upgrade detection has to look at the registry BEFORE the upsert below:
    // after it, every scan looks like a registered package (including the
    // first install) and every declared door would be treated as new.
    let is_upgrade = db
        .query_row(
            "SELECT version FROM plugins WHERE id = ?1",
            rusqlite::params![manifest.id],
            |r| r.get::<_, String>(0),
        )
        .map(|v: String| !v.is_empty())
        .unwrap_or(false);
    // A healthy package clears last run's fault note but must NOT flip the
    // user's enabled/disabled choice: that is theirs, not the scanner's.
    db.execute(
        "INSERT INTO plugins (id, version, manifest_json, dir, state, tier, ext_kind, fault_note)
         VALUES (?1, ?2, ?3, ?4, 'disabled', 1, 'extension', '')
         ON CONFLICT(id) DO UPDATE SET
             version = excluded.version,
             manifest_json = excluded.manifest_json,
             dir = excluded.dir,
             tier = 1,
             ext_kind = 'extension',
             fault_note = ''",
        rusqlite::params![manifest.id, manifest.version, raw_json, dir_str],
    )
    .map_err(|e| e.to_string())?;

    // Every declared permission starts at the default of its layer, not at a
    // blanket `ask`: local storage is usable out of the box, reads wait for one
    // answer, writes and network stay denied until granted on purpose
    // (permissions::Layer). Grants the user already set are preserved; rows for
    // permissions this manifest no longer declares are dropped so the UI cannot
    // show phantom toggles.
    let declared = manifest.permission_list();
    // Upgrade detection: a package that already had a registered version and
    // now declares a permission with no existing grant row is asking for
    // something NEW. New doors never inherit a default "allow" — per-call
    // doors start at `ask` (confirm on next use), host-chrome doors at `deny`.
    for perm in &declared {
        let had_row = db
            .exists(
                "SELECT COUNT(*) FROM plugin_grants WHERE plugin_id = ?1 AND permission = ?2",
                rusqlite::params![manifest.id, perm],
            )
            .unwrap_or(false);
        let initial = if is_upgrade && !had_row {
            let st = if asks_every_time(perm) { "ask" } else { "deny" };
            let _ = db.execute(
                "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
                rusqlite::params![manifest.id, "permission-added", format!("{perm} → {st}")],
            );
            st
        } else {
            layered_default(perm).as_str()
        };
        db.execute(
            "INSERT INTO plugin_grants (plugin_id, permission, host_version, state, risk_level)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(plugin_id, permission) DO UPDATE SET
                 risk_level = excluded.risk_level",
            rusqlite::params![
                manifest.id,
                perm,
                HOST_VERSION,
                initial,
                risk_of(perm).as_str()
            ],
        )
        .map_err(|e| e.to_string())?;
        // A host-chrome door has no act to interrupt, so an `ask` left over
        // from the older policy is a question the card can no longer show an
        // answer for: these rows are green or red. Old ambers land on red —
        // the door stays shut until the user opens it on purpose.
        if !asks_every_time(perm) {
            db.execute(
                "UPDATE plugin_grants SET state = 'deny'
                 WHERE plugin_id = ?1 AND permission = ?2 AND state = 'ask'",
                rusqlite::params![manifest.id, perm],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    let existing: Vec<String> = db
        .query_all(
            "SELECT permission FROM plugin_grants WHERE plugin_id = ?1",
            rusqlite::params![manifest.id],
            |r| r.get::<_, String>(0),
        )
        .map_err(|e| e.to_string())?;
    for perm in existing {
        if !declared.contains(&perm) {
            db.execute(
                "DELETE FROM plugin_grants WHERE plugin_id = ?1 AND permission = ?2",
                rusqlite::params![manifest.id, perm],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn build_entry(db: &Database, dir: &Path, manifest: &Manifest, note: String) -> ExtensionEntry {
    let state = read_state(db, &manifest.id).unwrap_or_else(|| "disabled".to_string());
    let stored: Vec<(String, String)> = db
        .query_all(
            "SELECT permission, state FROM plugin_grants WHERE plugin_id = ?1 ORDER BY permission",
            rusqlite::params![manifest.id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap_or_default();
    let scopes = all_scopes(db, &manifest.id);
    let dev_on = crate::user::is_dev_mode(db);

    let permissions = manifest
        .permission_list()
        .into_iter()
        .map(|name| {
            // No row means the persister never ran for this name; fall back to
            // the layer's default rather than a blanket `ask`.
            let raw = stored
                .iter()
                .find(|(p, _)| p == &name)
                .map(|(_, s)| s.as_str())
                .unwrap_or_else(|| layered_default(&name).as_str());
            // Garbage in the column reads as `deny`: fail closed.
            let state = PermissionState::parse(raw)
                .unwrap_or(PermissionState::Deny)
                .as_str()
                .to_string();
            let dev_override = dev_effective(dev_on, &name, &state) != state;
            let circle: Vec<String> = scopes
                .iter()
                .filter(|(perm, _)| perm == &name)
                .map(|(_, scope)| scope.clone())
                .collect();
            PermissionInfo {
                risk: risk_of(&name).as_str().to_string(),
                state,
                dev_override,
                layer: layer_of(&name).map(|l| l.as_str().to_string()),
                default_state: layered_default(&name).as_str().to_string(),
                each_time: asks_every_time(&name),
                can_restrict: scope_kind(&name).is_some(),
                scopes: circle,
                name,
            }
        })
        .collect();

    let is_enabled = state == "enabled";
    // A command or a theme is a promise the host keeps only while the package
    // runs. A faulted package carries no rows at all (see
    // `ExtensionEntry::fault`), so "off" is the only reason a listed promise
    // can be blocked.
    let off_reason = if is_enabled {
        String::new()
    } else {
        "not-enabled".to_string()
    };

    let contributions = manifest
        .contributions
        .iter()
        .filter_map(|c| {
            let view = manifest.views.iter().find(|v| v.id == c.view)?;
            let gate = manifest::slot_permission(&c.slot)?;
            let granted = stored
                .iter()
                .find(|(p, _)| p == gate)
                .map(|(_, s)| dev_effective(dev_on, &gate, s) == "allow")
                .unwrap_or(false);
            let (reachable, blocked) = if !is_enabled {
                (false, "not-enabled".to_string())
            } else if !granted {
                (false, "needs-grant".to_string())
            } else {
                (true, String::new())
            };
            Some(ContributionInfo {
                slot: c.slot.clone(),
                view: c.view.clone(),
                title: if c.title.trim().is_empty() {
                    view.title.clone()
                } else {
                    c.title.clone()
                },
                url: serve::view_url(&manifest.id, &view.entry),
                reachable,
                blocked,
            })
        })
        .collect();

    // 建议只取本宿主认识的那一个 key，同一 key 只留第一句（作者写重了不该
    // 在界面上变成两行）。理由超长就截断：一句建议不值得让安装失败。
    let mut seen_rec = std::collections::HashSet::new();
    let recommendations = manifest
        .recommendations
        .iter()
        .filter(|r| is_enabled && manifest::KNOWN_RECOMMENDATIONS.contains(&r.key.trim()))
        .filter(|r| seen_rec.insert(r.key.trim().to_string()))
        .map(|r| RecommendationInfo {
            key: r.key.trim().to_string(),
            reason: if r.reason.trim().is_empty() {
                "这个插件的后台任务要靠进程活着才能跑".to_string()
            } else {
                manifest::clamp_reason(&r.reason)
            },
        })
        .collect();

    ExtensionEntry {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        description: manifest.description.clone(),
        author: manifest.author.clone(),
        license: manifest.license.trim().to_string(),
        license_file: dir.join(manifest::LICENSE_FILE).is_file(),
        readme: read_readme(dir),
        state,
        fault_note: note,
        views: manifest
            .views
            .iter()
            .map(|v| ViewInfo {
                id: v.id.clone(),
                title: v.title.clone(),
                container: v.container.as_str().to_string(),
                entry: v.entry.clone(),
                description: v.description.clone(),
                url: serve::view_url(&manifest.id, &v.entry),
            })
            .collect(),
        permissions,
        contributions,
        recommendations,
        logic: manifest.logic.as_ref().map(|l| LogicInfo {
            entry: l.entry.clone(),
            events: l.events.clone(),
            commands: l
                .commands
                .iter()
                .map(|c| CommandInfo {
                    id: c.id.clone(),
                    title: c.title.clone(),
                    description: c.description.clone(),
                })
                .collect(),
        }),
        realtime: manifest.room_list(),
        rooms: {
            // Card 14: the registry is honest about *reachable* rooms. A room
            // listed only because the manifest mentions it would be a lie the
            // first time somebody clicked it.
            let net = grant_of(db, &manifest.id, "access:network").as_deref() == Some("allow");
            let enabled = is_enabled;
            manifest
                .room_decls()
                .iter()
                .map(|r| {
                    let (reachable, blocked) = if !enabled {
                        (false, "not-enabled".to_string())
                    } else if !net {
                        (false, "needs-network".to_string())
                    } else {
                        (true, String::new())
                    };
                    RoomInfo {
                        id: r.id.clone(),
                        title: r.label().to_string(),
                        seats: r.seats(),
                        detailed: !r.title.trim().is_empty() || r.max != 0,
                        reachable,
                        blocked,
                    }
                })
                .collect()
        },
        commands: {
            // Card 15: same shape as the room registry, same honesty. A command
            // listed while the package is off would be a click that does
            // nothing — the composer only offers commands of enabled packages,
            // so the index says `reachable: false` instead of pretending.
            //
            // Card 35 adds the second half: the composer is a class of input, so
            // a package needs `commands` before its triggers are offered at all.
            let granted =
                grant_of(db, &manifest.id, "commands").as_deref() == Some("allow");
            let (reachable, blocked) = if !is_enabled {
                (false, off_reason.clone())
            } else if !granted {
                (false, "needs-grant".to_string())
            } else {
                (true, String::new())
            };
            manifest
                .logic
                .as_ref()
                .map(|l| {
                    l.commands
                        .iter()
                        .map(|c| CommandEntry {
                            id: c.id.clone(),
                            trigger: format!("/{}", c.id),
                            title: c.label().to_string(),
                            description: c.description.clone(),
                            reachable,
                            blocked: blocked.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default()
        },
        themes: {
            // Card 16: the pack is a promise like everything else in this card.
            // A theme only exists while its package runs — wearing the colours
            // of a package the user just switched off would be the loudest
            // possible version of "the UI is lying".
            //
            // Card 34: and only if the user let it repaint the window at all.
            let granted =
                grant_of(db, &manifest.id, "ui:theme").as_deref() == Some("allow");
            let (reachable, blocked) = if !is_enabled {
                (false, off_reason.clone())
            } else if !granted {
                (false, "needs-grant".to_string())
            } else {
                (true, String::new())
            };
            manifest
                .all_themes()
                .into_iter()
                .map(|t| {
                    let (primary, accent) = (
                        manifest::parse_hex(&t.primary).unwrap_or_default(),
                        manifest::parse_hex(&t.accent).unwrap_or_default(),
                    );
                    let mut info = ThemeInfo {
                        id: t.pack_id().to_string(),
                        name: t.label(&manifest.name).to_string(),
                        primary_rgb: manifest::hex_to_triplet(&primary),
                        accent_rgb: manifest::hex_to_triplet(&accent),
                        primary,
                        accent,
                        surface: String::new(),
                        surface_rgb: String::new(),
                        surface_alt_rgb: String::new(),
                        ink: String::new(),
                        ink_rgb: String::new(),
                        text_secondary_rgb: String::new(),
                        border_rgb: String::new(),
                        dark: false,
                        backdrop: t.backdrop_token().to_string(),
                        reachable,
                        blocked: blocked.clone(),
                    };
                    // Host-derived neutral palette: the package only names the
                    // two endpoints it can see in its own preview; every
                    // surrounding token is mixed here so readability stays the
                    // host's promise (contrast was checked at install time).
                    if let (Some(surface), Some(ink)) = (&t.surface, &t.ink) {
                        if let (Some(sc), Some(kc)) = (
                            manifest::hex_rgb(surface),
                            manifest::hex_rgb(ink),
                        ) {
                            let dark = manifest::is_dark_colour(sc);
                            let alt = if dark {
                                manifest::mix_rgb(sc, (0, 0, 0), 0.22)
                            } else {
                                manifest::mix_rgb(sc, kc, 0.035)
                            };
                            let secondary = manifest::mix_rgb(kc, sc, 0.35);
                            let border = manifest::mix_rgb(kc, sc, 0.14);
                            info.surface = manifest::parse_hex(surface).unwrap_or_default();
                            info.surface_rgb = manifest::rgb_triplet(sc);
                            info.surface_alt_rgb = manifest::rgb_triplet(alt);
                            info.ink = manifest::parse_hex(ink).unwrap_or_default();
                            info.ink_rgb = manifest::rgb_triplet(kc);
                            info.text_secondary_rgb = manifest::rgb_triplet(secondary);
                            info.border_rgb = manifest::rgb_triplet(border);
                            info.dark = dark;
                        }
                    }
                    info
                })
                .collect()
        },
        http: manifest.http.as_ref().map(|h| {
            // Card 18: same honesty as every other promise. Both the switch and
            // the grant are needed, and the card says which one is missing.
            let granted = grant_of(db, &manifest.id, "http").as_deref() == Some("allow");
            let (reachable, blocked) = if !is_enabled {
                (false, "not-enabled".to_string())
            } else if !granted {
                (false, "needs-grant".to_string())
            } else {
                (true, String::new())
            };
            HttpInfo {
                hosts: h
                    .hosts
                    .iter()
                    .filter_map(|raw| manifest::parse_host_entry(raw).ok())
                    .map(|r| r.render())
                    .collect(),
                reachable,
                blocked,
            }
        }),
        services: services_for(db, manifest),
        catalog: crate::permissions::catalog(),
    }
}
/// The package's README, capped so one enthusiastic author cannot turn the
/// settings card into a novel. Bytes are lossily decoded: a README is prose,
/// not a payload, and a broken byte must not fault the whole package.
fn read_readme(dir: &Path) -> String {
    const MAX_README: usize = 4000;
    let Ok(bytes) = std::fs::read(dir.join(manifest::README_FILE)) else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut out = String::new();
    for ch in text.chars() {
        if out.len() + ch.len_utf8() > MAX_README {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

// ---------------------------------------------------------------------------
// User decisions
// ---------------------------------------------------------------------------

fn read_state(db: &Database, id: &str) -> Option<String> {
    db.query_row(
        "SELECT state FROM plugins WHERE id = ?1",
        rusqlite::params![id],
        |r| r.get::<_, String>(0),
    )
    .ok()
}

/// Stored state for `id` (`enabled` / `disabled` / `fault`), None if unknown.
pub fn state_of(db: &Database, id: &str) -> Option<String> {
    read_state(db, id)
}

/// Which host services are actually live for this package **right now**.
///
/// This is the loader's answer to "what can I actually call?": computed from
/// the user's grants, never from what the manifest wishes. A package that wants
/// storage but has not been allowed storage gets an empty list, and its view
/// can degrade instead of throwing a red error at the user.
///
/// Deliberately not derived by name from `permissions`: two packages can both
/// declare `access:network` and only one also declares a room, and a permission
/// without an implementation is not a service.
pub fn services_for(db: &Database, manifest: &Manifest) -> Vec<String> {
    // A behaviour door that is set to `ask` is *usable*: the call will raise the
    // question when it happens. Only `deny` (or a door with no row at all)
    // takes the service away. Host-chrome doors are the opposite — they either
    // exist or they do not — so they stay on `allow` only.
    let usable = |perm: &str| match grant_of(db, &manifest.id, perm).as_deref() {
        Some("allow") => true,
        Some("ask") => asks_every_time(perm),
        _ => false,
    };
    let mut out = Vec::new();
    if usable("storage") {
        out.push("storage".to_string());
    }
    if !manifest.room_list().is_empty() && usable("access:network") {
        out.push("realtime".to_string());
    }
    if usable("send:messages") || usable("send:messages:text") || usable("send:messages:media") {
        out.push("chat".to_string());
    }
    // Card 21: raising a notice needs nothing from the package but the grant.
    if usable("notify") {
        out.push("notify".to_string());
    }
    // Cards 22 and 30: the clipboard door, either half.
    if usable("clipboard:write") || usable("clipboard:read") {
        out.push("clipboard".to_string());
    }
    // Card 27: the history window. Same conversation the view was opened in.
    if usable("read:messages:text") || usable("read:messages") || usable("read:messages:media") {
        out.push("messages".to_string());
    }
    // Cards 23 and 25: picked files, handed-over folders (same service).
    if usable("files:read:picked") || usable("files:read:common") {
        out.push("files".to_string());
    }
    // Card 18: the proxy is a service only when the package declared hosts *and*
    // the user did not refuse it. A view that sees no `http` here should render a
    // degraded panel, not a "request failed" banner.
    if manifest
        .http
        .as_ref()
        .is_some_and(|h| !h.hosts.is_empty())
        && usable("http")
    {
        out.push("http".to_string());
    }
    // Cards 32–35: the doors that open host chrome rather than data. Each is
    // one grant, and the host side reads the same list before it draws anything
    // — so a refused door is a panel that does not appear, not a red error.
    for (perm, service) in [
        ("log", "log"),
        ("ui:sidebar", "sidebar"),
        ("ui:canvas", "canvas"),
        ("ui:theme", "theme"),
        ("commands", "commands"),
    ] {
        if grant_of(db, &manifest.id, perm).as_deref() == Some("allow") {
            out.push(service.to_string());
        }
    }
    // Remote collaboration: the plugin only receives these service names when
    // the user has actually opened the L4 door (or left it at "ask", which
    // still requires a host-owned confirmation at the moment of use).
    if usable("screen:capture") {
        out.push("screen".to_string());
    }
    if usable("input:control") {
        out.push("input".to_string());
    }
    out
}

/// What the host promises this package's *documents* (card 12).
///
/// `None` = every file is served byte-for-byte, exactly as a browser would
/// serve it. `Some` = HTML documents get the `localStorage` shim injected,
/// primed with the package's own drawer. Two conditions, both the user's:
/// the manifest asked (`compat: ["localStorage"]`) and the drawer is allowed
/// (`storage` = `allow`). A package that asked but was refused gets no shim —
/// the page then behaves like any other opaque-origin frame, loudly.
pub fn web_compat(db: &Database, id: &str) -> Option<serve::Compat> {
    let m = stored_manifest(db, id).ok()?;
    if !m
        .compat
        .iter()
        .any(|c| c == manifest::COMPAT_LOCAL_STORAGE)
    {
        return None;
    }
    if grant_of(db, id, "storage").as_deref() != Some("allow") {
        return None;
    }
    let snapshot = storage::snapshot(db, id).ok()?;
    Some(serve::Compat {
        local_storage: true,
        snapshot,
    })
}

/// One line of the host's ledger, as a card can show it (card 19).
///
/// The audit table has been written since card 7 and read by nobody: every
/// refused call left a row the user never saw. A ledger nobody can read is a
/// diary, not accountability — so the card now asks for the last few lines.
#[derive(Debug, Clone, Serialize)]
pub struct AuditLine {
    /// SQLite's `datetime('now')`, UTC, `YYYY-MM-DD HH:MM:SS`.
    pub at: String,
    /// `enable` / `install` / `net-request` / `chat-send` / `uninstall` …
    pub action: String,
    /// Human sentence the host wrote when the thing happened.
    pub detail: String,
}

/// The last `limit` rows the host wrote about this package.
///
/// Read-only and deliberately small: the card shows a handful, not a log
/// viewer. `limit` is clamped so a page cannot ask for the whole table.
pub fn recent_audit(db: &Database, id: &str, limit: usize) -> Result<Vec<AuditLine>, String> {
    if !manifest::valid_id(id) {
        return Err("not a valid extension id".to_string());
    }
    let cap = limit.clamp(1, 50) as i64;
    db.query_all(
        "SELECT at, action, detail FROM plugin_audit WHERE plugin_id = ?1 ORDER BY id DESC LIMIT ?2",
        &[&id, &cap],
        |r| {
            Ok(AuditLine {
                at: r.get(0)?,
                action: r.get(1)?,
                detail: r.get(2)?,
            })
        },
    )
    .map_err(|e| format!("could not read the audit: {e}"))
}

/// What the user actually chose for one door (`allow` / `ask` / `deny` /
/// `restricted`), None if the manifest never declared it. This is the raw row;
/// use [`grant_of`] for "what the host will honour right now".
pub fn stored_grant_of(db: &Database, id: &str, permission: &str) -> Option<String> {
    db.query_row(
        "SELECT state FROM plugin_grants WHERE plugin_id = ?1 AND permission = ?2",
        rusqlite::params![id, permission],
        |r| r.get::<_, String>(0),
    )
    .ok()
}

/// Apply the developer-mode override on top of a stored state.
///
/// Only `ask` on a door named in `permissions::DEV_EDITABLE` moves, and only to
/// `allow`. `deny` and `restricted` stay as stored; a door outside the list is
/// never touched. Turning the switch off restores the stored state verbatim
/// because the row is never rewritten.
fn dev_effective(dev_on: bool, permission: &str, stored: &str) -> String {
    if dev_on && stored == "ask" && dev_editable(permission) {
        "allow".to_string()
    } else {
        stored.to_string()
    }
}

/// One permission's effective state (`allow` / `ask` / `deny` / `restricted`),
/// None if the manifest never declared it. Read the row, never the package: a
/// user's decision lives in the database. This is the single place developer
/// mode is applied — every caller sees the same answer.
pub fn grant_of(db: &Database, id: &str, permission: &str) -> Option<String> {
    let stored = stored_grant_of(db, id, permission)?;
    Some(dev_effective(
        crate::user::is_dev_mode(db),
        permission,
        &stored,
    ))
}

/// Would `permission` be granted for `scope` right now, without asking anybody?
///
/// `allow` is a yes; `restricted` is a yes only inside the circle the user drew;
/// `ask` is *not* a yes here — this answers "is the door open", and an
/// unanswered question is a closed door for anything that merely lists what
/// could happen (卡 J's tool panel). The actual call still goes through
/// [`guard_scoped`] and may ask at that moment.
pub fn grant_allows(db: &Database, id: &str, permission: &str, scope: &str) -> bool {
    match grant_of(db, id, permission).as_deref() {
        Some("allow") => true,
        Some("restricted") => scope_covers(db, id, permission, scope),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Asking at the moment of use
// ---------------------------------------------------------------------------
//
// `ask` used to be an unanswered question that blocked the master switch: a
// package with one `ask` row could not be turned on at all, and the card had to
// nag until every row was settled. That is not what the state means. It means
// "before you do this, ask me" — so the question is asked when the package
// actually reaches for the door, and the answer can be "yes, just this once".

/// One question the host is waiting on, as the window sees it.
#[derive(Debug, Clone, Serialize)]
pub struct AskTicket {
    pub id: u64,
    /// Extension id, so the window can show which package is asking.
    pub plugin: String,
    /// The package's display name.
    pub name: String,
    pub permission: String,
    pub risk: String,
    /// What it is about to do, in the package's own call terms.
    pub detail: String,
    /// `true` for the per-session desktop confirmations: the "always" button
    /// would be a lie, because the next share / control grant asks again.
    pub once_only: bool,
}

type Pending = Mutex<std::collections::HashMap<u64, mpsc::Sender<String>>>;

fn pending() -> &'static Pending {
    static PENDING: OnceLock<Pending> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn ask_window() -> &'static OnceLock<tauri::AppHandle> {
    static WINDOW: OnceLock<tauri::AppHandle> = OnceLock::new();
    &WINDOW
}

/// Wire the window that answers `ask` doors. Called once from `setup`.
pub fn attach_ask_window(app: &tauri::AppHandle) {
    let _ = ask_window().set(app.clone());
}

/// Answer a waiting question. `allow` = this once, `always` = stop asking,
/// anything else = no.
///
/// The caller that raised the question is parked on a worker thread until this
/// lands (or two minutes pass). Every command that can reach [`guard`] is
/// therefore marked `#[tauri::command(async)]`: a question asked from the main
/// thread would freeze the window that has to draw it.
pub fn answer_ask(id: u64, verdict: &str) -> Result<(), String> {
    let tx = pending()
        .lock()
        .map_err(|_| "the ask queue is poisoned".to_string())?
        .remove(&id)
        .ok_or_else(|| "that question is no longer waiting".to_string())?;
    tx.send(verdict.to_string())
        .map_err(|_| "the package stopped waiting for an answer".to_string())
}

fn ask_ticket(
    db: &Database,
    id: &str,
    permission: &str,
    detail: &str,
    once_only: bool,
) -> Result<String, String> {
    let Some(app) = ask_window().get() else {
        // Headless (tests, CLI): there is nobody to ask, so the door stays shut.
        return Err(format!(
            "`{permission}` needs an answer and no window is open to ask in"
        ));
    };
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let ticket_id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    pending()
        .lock()
        .map_err(|_| "the ask queue is poisoned".to_string())?
        .insert(ticket_id, tx);

    let name = db
        .query_row(
            "SELECT name FROM plugins WHERE id = ?1",
            rusqlite::params![id],
            |r| r.get::<_, String>(0),
        )
        .unwrap_or_else(|_| id.to_string());
    let ticket = AskTicket {
        id: ticket_id,
        plugin: id.to_string(),
        name,
        permission: permission.to_string(),
        risk: risk_of(permission).as_str().to_string(),
        detail: detail.to_string(),
        once_only,
    };
    if let Err(e) = app.emit("ext:permission-ask", &ticket) {
        if let Ok(mut map) = pending().lock() {
            map.remove(&ticket_id);
        }
        return Err(format!("could not ask: {e}"));
    }
    // Long enough for a human to read it, short enough that a guest is not
    // parked forever if the window is gone.
    let verdict = rx.recv_timeout(Duration::from_secs(120));
    if let Ok(mut map) = pending().lock() {
        map.remove(&ticket_id);
    }
    verdict.map_err(|_| format!("`{permission}`: no answer in time, so no"))
}

fn ask_user(
    db: &Database,
    id: &str,
    permission: &str,
    detail: &str,
) -> Result<(), String> {
    match ask_ticket(db, id, permission, detail, false)?.as_str() {
        "allow" => Ok(()),
        "always" => set_permission(db, id, permission, "allow"),
        _ => Err(format!("`{permission}`: the user said no")),
    }
}

/// A host-owned confirmation that is deliberately *not* remembered: used by
/// the desktop sharing / input-control doors so even an `allow` grant still
/// asks the person at the start of every share or control lease. The ticket
/// hides the "always allow" button — there is nothing to remember by design.
pub fn ask_once(
    db: &Database,
    id: &str,
    permission: &str,
    detail: &str,
) -> Result<(), String> {
    match ask_ticket(db, id, permission, detail, true)?.as_str() {
        "allow" | "always" => Ok(()),
        _ => Err(format!("`{permission}`: the user said no")),
    }
}

/// The gate every behavioural door goes through.
///
/// `allow` → through. `deny` → refused. `ask` → the window asks, right now,
/// about this call; the package waits for the answer. A door the manifest never
/// declared has no row and is refused (fail closed).
///
/// `detail` is the sentence the user reads in the question ("把 1,204 个字符放进
/// 剪贴板"), so it must describe *this* call, not the capability in general.
pub fn guard(db: &Database, id: &str, permission: &str, detail: &str) -> Result<(), String> {
    match grant_of(db, id, permission).as_deref() {
        Some("allow") => Ok(()),
        Some("deny") => Err(format!("permission `{permission}` is denied")),
        Some("ask") if asks_every_time(permission) => ask_user(db, id, permission, detail),
        Some("ask") => Err(format!(
            "permission `{permission}` is not allowed — it is answered in the extensions card, not per call"
        )),
        // No row at all: the manifest never declared this door. Nothing to ask;
        // a door the package did not name is not a door it gets to use.
        _ => Err(format!("`{id}` has not declared `{permission}`")),
    }
}

/// The circle attached to one grant: the hosts or the conversations the user
/// ticked. Sorted, because the card draws them and a stable order is the
/// difference between "the list I saw" and "a list that shuffles".
pub fn scopes_of(db: &Database, id: &str, permission: &str) -> Vec<String> {
    db.query_all(
        "SELECT scope FROM perm_scopes WHERE plugin_id = ?1 AND permission = ?2 ORDER BY scope",
        rusqlite::params![id, permission],
        |r| r.get::<_, String>(0),
    )
    .unwrap_or_default()
}

/// Every circle row of a package, for the card (one read instead of one per
/// permission row).
pub fn all_scopes(db: &Database, id: &str) -> Vec<(String, String)> {
    db.query_all(
        "SELECT permission, scope FROM perm_scopes WHERE plugin_id = ?1 ORDER BY permission, scope",
        rusqlite::params![id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )
    .unwrap_or_default()
}

/// Add or remove one item of the circle.
///
/// Three rules, all enforced here rather than in the card:
///
///   1. the permission must be declared by the package, and must be one of the
///      two doors that *has* a circle at all;
///   2. for `http`, the host must already be in the manifest's own allowlist —
///      the user circles what the package asked for, they never hand it a host
///      the package never declared (narrowing, never widening);
///   3. for `send:messages*`, the target must be a conversation this account
///      actually has: an accepted friend, or a group it is still in.
pub fn set_scope(
    db: &Database,
    id: &str,
    permission: &str,
    scope: &str,
    present: bool,
) -> Result<(), String> {
    let manifest = stored_manifest(db, id)?;
    if !manifest.permissions.iter().any(|p| p == permission) {
        return Err(format!("`{permission}` is not declared by `{id}`"));
    }
    let Some(kind) = scope_kind(permission) else {
        return Err(format!(
            "`{permission}` has nothing to circle — only http (hosts) and send:messages (conversations) can be held inside one"
        ));
    };
    let scope = scope.trim();
    if scope.is_empty() {
        return Err("an empty scope is not a circle".into());
    }

    if present {
        match kind {
            ScopeKind::Host => {
                let parsed = parse_host_entry(scope).map_err(|e| format!("`{scope}`: {e}"))?;
                let rules = net::rules_of(db, id);
                // Narrowing only: a rule the manifest declared, or a smaller one
                // inside it (one host of a declared wildcard).
                if !rules.iter().any(|r| r.subsumes(&parsed)) {
                    let allowed = rules
                        .iter()
                        .map(|r| r.render())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(format!(
                        "`{scope}` is not in this extension's declared hosts ({allowed})"
                    ));
                }
                // Store the normalised spelling so matching and display agree.
                db.execute(
                    "INSERT OR IGNORE INTO perm_scopes (plugin_id, permission, scope)
                     VALUES (?1, ?2, ?3)",
                    rusqlite::params![id, permission, parsed.render()],
                )
                .map_err(|e| e.to_string())?;
            }
            ScopeKind::Peer => {
                if !conversation_exists(db, scope) {
                    return Err(format!(
                        "`{scope}` is neither a friend nor a group this account is in"
                    ));
                }
                db.execute(
                    "INSERT OR IGNORE INTO perm_scopes (plugin_id, permission, scope)
                     VALUES (?1, ?2, ?3)",
                    rusqlite::params![id, permission, scope],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        return Ok(());
    }

    // Removing. A `restricted` grant with an empty circle is on but dead, which
    // is not a state the card can explain — so the last item cannot go alone.
    let state = grant_of(db, id, permission).unwrap_or_default();
    if state == "restricted" && scopes_of(db, id, permission).len() <= 1 {
        return Err(format!(
            "`{permission}` is restricted — switch it off before emptying the circle, or leave one item in it"
        ));
    }
    db.execute(
        "DELETE FROM perm_scopes WHERE plugin_id = ?1 AND permission = ?2 AND scope = ?3",
        rusqlite::params![id, permission, scope],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Is this a conversation the account has? Peers are accepted friends (the
/// assistant is one of them); groups are anything not disbanded.
fn conversation_exists(db: &Database, target: &str) -> bool {
    if crate::groups::get_groups(db)
        .into_iter()
        .any(|g| g.topic == target && !g.disbanded)
    {
        return true;
    }
    crate::friends::get_friends(db)
        .into_iter()
        .any(|f| f.peer_id == target && f.is_accepted)
}

/// Does the circle cover this act?
fn scope_covers(db: &Database, id: &str, permission: &str, scope: &str) -> bool {
    let circle = scopes_of(db, id, permission);
    if circle.is_empty() {
        return false;
    }
    match scope_kind(permission) {
        Some(ScopeKind::Host) => {
            // `scope` arrives as `scheme://host:port`, rendered by the caller.
            let Some((scheme, rest)) = scope.split_once("://") else {
                return false;
            };
            let Some((host, port)) = rest.rsplit_once(':') else {
                return false;
            };
            let Ok(port) = port.parse::<u16>() else {
                return false;
            };
            circle.iter().any(|entry| match parse_host_entry(entry) {
                Ok(rule) => rule.covers(scheme, host, port),
                Err(_) => false,
            })
        }
        Some(ScopeKind::Peer) => circle.iter().any(|entry| entry == scope),
        None => false,
    }
}

/// [`guard`], plus the circle. Used by the two doors that can be restricted.
///
/// `restricted` means on-inside-the-circle. Outside it the answer is a refusal
/// with the reason attached — not a warning, and not a question: the user has
/// already answered "only these" by drawing the circle.
pub fn guard_scoped(
    db: &Database,
    id: &str,
    permission: &str,
    scope: &str,
    detail: &str,
) -> Result<(), String> {
    match grant_of(db, id, permission).as_deref() {
        Some("restricted") => {
            if scope_covers(db, id, permission, scope) {
                Ok(())
            } else {
                Err(format!(
                    "`{permission}` is limited to what you circled; `{scope}` is outside it"
                ))
            }
        }
        _ => guard(db, id, permission, detail),
    }
}

/// Load the manifest the registry stored for `id` (the single source of what
/// this extension declared — never a second read of the folder, so a
/// half-edited package cannot drift between list and toggle).
pub(crate) fn stored_manifest(db: &Database, id: &str) -> Result<Manifest, String> {
    let raw: String = db
        .query_row(
            "SELECT manifest_json FROM plugins WHERE id = ?1",
            rusqlite::params![id],
            |r| r.get::<_, String>(0),
        )
        .map_err(|_| format!("unknown extension `{id}` — refresh the list first"))?;
    let m = Manifest::parse(raw.as_bytes()).map_err(|e| format!("`{id}` is not runnable: {e}"))?;
    Ok(m)
}

/// Master switch.
///
/// An `ask` row does not block this: `ask` means "ask me at the moment you do
/// it", not "answer me before you may start". A package with three unanswered
/// behaviour doors turns on and asks each one the first time it reaches for it.
/// Doors that build host chrome have no such moment; for those an `ask` simply
/// stays shut until it is answered in the card.
pub fn set_enabled(db: &Database, id: &str, enabled: bool) -> Result<(), String> {
    set_enabled_at(db, &extensions_root(), id, enabled)
}

/// [`set_enabled`] against an explicit root (tests, side loads).
///
/// Enabling runs the guest's `on-load` once. A guest that refuses to start is
/// switched straight back off with the reason attached: an extension that only
/// half-works must not sit in the UI pretending to be on.
pub fn set_enabled_at(db: &Database, root: &Path, id: &str, enabled: bool) -> Result<(), String> {
    // Parse-only gate: a package whose manifest no longer validates must not
    // be switchable back on from a stale row.
    let _manifest = stored_manifest(db, id)?;
    db.execute(
        "UPDATE plugins SET state = ?2, fault_note = '' WHERE id = ?1",
        rusqlite::params![id, if enabled { "enabled" } else { "disabled" }],
    )
    .map_err(|e| e.to_string())?;

    let dir = root.join(id);
    if enabled {
        if let Err(e) = runtime::on_load_at(root, db, id) {
            let note = format!("on-load failed: {e}");
            let _ = db.execute(
                "UPDATE plugins SET state = 'disabled', fault_note = ?2 WHERE id = ?1",
                rusqlite::params![id, note],
            );
            runtime::forget_at(&dir);
            runtime::refresh(db, root);
            return Err(note);
        }
    } else {
        // Switching off must actually stop the guest, not just hide it: the
        // cached instance (and whatever it kept in memory) is dropped.
        runtime::forget_at(&dir);
        // A live room outliving its switch would be a door with no handle.
        channel::close_all(id);
        // Same for the chat budget: switching back on starts from zero.
        chat::forget(id);
        // Card 27: the read window, same rule.
        messages::forget(id);
        // And for the outbound budget (card 18).
        net::forget(id);
        // And the notice budget (card 21).
        notify::forget(id);
        // And the clipboard budget (card 22).
        clipboard::forget(id);
        // And every handle it picked (card 23).
        files::forget(id);
        // Remote collaboration: turning the package off must never leave a
        // screen share or a control lease running with no UI to stop it.
        desktop::forget(id);
    }
    runtime::refresh(db, root);
    Ok(())
}

/// One permission, one switch. Nothing is granted in bundles (card 2).
pub fn set_permission(db: &Database, id: &str, permission: &str, state: &str) -> Result<(), String> {
    let manifest = stored_manifest(db, id)?;
    if !manifest.permissions.iter().any(|p| p == permission) {
        return Err(format!("`{permission}` is not declared by `{id}`"));
    }
    let parsed = PermissionState::parse(state)
        .ok_or_else(|| format!("state must be allow/ask/deny/restricted, got `{state}`"))?;
    // `restricted` is only meaningful where there is something to circle, and
    // an empty circle would be a switch that is on but can never act.
    if parsed == PermissionState::Restricted {
        if scope_kind(permission).is_none() {
            return Err(format!(
                "`{permission}` has nothing to circle — only http and send:messages can be held at restricted"
            ));
        }
        if scopes_of(db, id, permission).is_empty() {
            return Err(format!(
                "circle at least one item for `{permission}` before restricting it"
            ));
        }
    }
    // Behaviour doors can go back to `ask` while the package runs: the next
    // call asks instead of acting. Host-chrome doors cannot — there is no call
    // to interrupt, so switching one to `ask` mid-run would either keep a panel
    // the user just took back or blank a panel with no question asked.
    if parsed == PermissionState::Ask
        && read_state(db, id).as_deref() == Some("enabled")
        && !asks_every_time(permission)
    {
        return Err(format!(
            "`{permission}` opens host chrome, not a per-call door — answer it allow or deny"
        ));
    }
    db.execute(
        "INSERT INTO plugin_grants (plugin_id, permission, host_version, state, risk_level)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(plugin_id, permission) DO UPDATE SET
             state = excluded.state,
             host_version = excluded.host_version,
             risk_level = excluded.risk_level",
        rusqlite::params![
            id,
            permission,
            HOST_VERSION,
            parsed.as_str(),
            risk_of(permission).as_str()
        ],
    )
    .map_err(|e| e.to_string())?;
    // Taking back either desktop door drops live capture/control immediately.
    if matches!(permission, "screen:capture" | "input:control")
        && matches!(parsed, PermissionState::Deny | PermissionState::Restricted)
    {
        desktop::forget(id);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Removal (card 17)
// ---------------------------------------------------------------------------

/// Take a package off this machine: folder, rows, drawer, cached guest.
///
/// Refuses while it is enabled — uninstalling a running package is a race
/// between the delete and whatever the guest is doing, and "it asked twice in
/// ten milliseconds and one of them half-worked" is not a state anyone wants to
/// debug. The UI's one button does the two steps in order.
///
/// The folder removed is `root/<id>`, and `id` is only accepted when the current
/// scan published exactly that id: a caller cannot name a path the host never
/// indexed. The audit trail is deliberately kept (and gets an `uninstall` line):
/// "this id existed here, and this is what it did" survives the package.
pub fn uninstall(db: &Database, id: &str) -> Result<(), String> {
    uninstall_at(db, &extensions_root(), id)
}

/// [`uninstall`] against an explicit root (tests, side loads).
pub fn uninstall_at(db: &Database, root: &Path, id: &str) -> Result<(), String> {
    // Never build a path from an unvalidated string: this is the one place in
    // the extension code that deletes a directory.
    if !manifest::valid_id(id) {
        return Err(format!("`{id}` is not a valid extension id"));
    }
    let entry = scan_at(db, root)
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| format!("no extension `{id}` in {}", root.display()))?;
    if entry.state == "enabled" {
        return Err("switch the extension off before uninstalling it".to_string());
    }

    // Runtime first: a cached guest holding an open handle is the usual reason a
    // folder delete fails on Windows, and forgetting it costs one hash lookup.
    runtime::forget_at(&root.join(id));
    channel::close_all(id);
    chat::forget(id);
    messages::forget(id);
    dev::forget(id);
    net::forget(id);
    notify::forget(id);
    clipboard::forget(id);
    files::forget(id);
    desktop::forget(id);
    folders::forget(db, id);

    // Then the rows. Grants and the storage drawer are the two things the user
    // would be surprised to find still there after "删掉".
    for sql in [
        "DELETE FROM plugin_grants WHERE plugin_id = ?1",
        "DELETE FROM perm_scopes WHERE plugin_id = ?1",
        "DELETE FROM ext_kv WHERE ext_id = ?1",
        "DELETE FROM ext_fingerprints WHERE plugin_id = ?1",
        "DELETE FROM plugins WHERE id = ?1",
    ] {
        db.execute(sql, rusqlite::params![id])
            .map_err(|e| format!("cannot clear the records of `{id}`: {e}"))?;
    }

    let dir = root.join(id);
    // A symlinked package folder is removed as a link, never followed: the
    // target may be anywhere on disk and is not ours to delete.
    let is_link = std::fs::symlink_metadata(&dir)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    let removal = if is_link {
        std::fs::remove_dir(&dir).or_else(|_| std::fs::remove_file(&dir))
    } else {
        std::fs::remove_dir_all(&dir)
    };
    if let Err(e) = removal {
        // The rows are already gone, so the next scan sees a folder it no longer
        // indexes — the package is inert either way. Say what happened.
        return Err(format!(
            "records cleared, but the folder could not be deleted ({}): {e}",
            dir.display()
        ));
    }

    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![id, "uninstall", dir.display().to_string()],
    );

    runtime::refresh(db, root);
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        root: PathBuf,
        db: Database,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn fixture(tag: &str) -> Fixture {
        let root = std::env::temp_dir().join(format!(
            "cchat-ext-{}-{}-{}",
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
        Fixture { root: root.join("ext"), db }
    }

    fn install(fx: &Fixture, folder: &str, manifest: &str) {
        let dir = fx.root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
        std::fs::write(dir.join("panel.html"), b"<html><body>hi</body></html>").unwrap();
    }

    fn notes_manifest(perms: &str) -> String {
        format!(
            r#"{{"manifest_version":2,"id":"cc.notes","name":"Notes","version":"1.2.0",
                "description":"scratch notes","author":"z",
                "views":[{{"id":"main","title":"Notes","container":"sidebar","entry":"panel.html"}}],
                "permissions":[{perms}]}}"#
        )
    }

    /// 卡 G：贡献点是入口，不是权限。它出现与否，取决于包开着、门给了。
    #[test]
    fn a_contribution_appears_only_when_its_package_and_door_allow_it() {
        let fx = fixture("contrib");
        install(
            &fx,
            "cc.notes",
            &notes_manifest(r#""ui:canvas""#).replace(
                r#""permissions":["ui:canvas"]}"#,
                r#""permissions":["ui:canvas"],"contributions":[{"slot":"chat.header","view":"main","title":"笔记"}]}"#,
            ),
        );

        // 装好但没开：入口不该出现——一个点开是空白的 chip 比没有更糟。
        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list[0].contributions.len(), 1);
        assert!(!list[0].contributions[0].reachable);
        assert_eq!(list[0].contributions[0].blocked, "not-enabled");
        assert_eq!(list[0].contributions[0].title, "笔记");
        assert!(list[0].contributions[0].url.contains("ccasset"));

        set_enabled_at(&fx.db, &fx.root, "cc.notes", true).unwrap();
        let list = scan_at(&fx.db, &fx.root);
        assert!(
            list[0].contributions[0].reachable,
            "ui:canvas 是 L1，装好即开"
        );

        set_permission(&fx.db, "cc.notes", "ui:canvas", "deny").unwrap();
        let list = scan_at(&fx.db, &fx.root);
        assert!(!list[0].contributions[0].reachable);
        assert_eq!(list[0].contributions[0].blocked, "needs-grant");
    }

    /// 卡 F 修正：建议是"劝"，不是"设"。未知 key 静默忽略（那可能是给更新
    /// 的宿主写的），读一遍建议也绝不碰真正的设置值。
    #[test]
    fn a_recommendation_is_advice_and_unknown_keys_are_ignored() {
        let fx = fixture("rec");
        install(
            &fx,
            "cc.notes",
            &notes_manifest(r#""ui:sidebar""#).replace(
                r#""permissions":["ui:sidebar"]}"#,
                r#""permissions":["ui:sidebar"],"recommendations":[
                    {"key":"close_to_tray","reason":"定时任务要靠进程活着才能跑"},
                    {"key":"always_on_top","reason":"我是给以后的宿主写的"}
                ]}"#,
            ),
        );
        // 未知 key 不影响安装：包是好的，不是 fault。
        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list[0].state, "disabled");
        assert!(list[0].fault_note.is_empty(), "{}", list[0].fault_note);
        // 包没开：没有立场要求你常驻，一条也不印。
        assert!(list[0].recommendations.is_empty());

        set_enabled_at(&fx.db, &fx.root, "cc.notes", true).unwrap();
        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list[0].recommendations.len(), 1, "{:?}", list[0].recommendations);
        let rec = &list[0].recommendations[0];
        assert_eq!(rec.key, "close_to_tray");
        assert_eq!(rec.reason, "定时任务要靠进程活着才能跑");

        // 读建议不写设置：查之前之后，`close_to_tray` 都还是"没说"。
        let before = crate::user::get_setting(&fx.db, crate::tray::SETTING);
        let _ = scan_at(&fx.db, &fx.root);
        let after = crate::user::get_setting(&fx.db, crate::tray::SETTING);
        assert_eq!(before, after, "listing a suggestion must not flip it");
        assert!(!crate::tray::enabled(&fx.db), "建议不能把驻留改成开");
    }

    /// 理由是一行字：太长就截，空着就给宿主自己的那句话，都不许让安装失败。
    #[test]
    fn a_reason_is_clamped_to_one_line_and_never_blocks_an_install() {
        let long = "理由".repeat(80);
        let fx = fixture("rec-long");
        install(
            &fx,
            "cc.notes",
            &notes_manifest(r#""ui:sidebar""#).replace(
                r#""permissions":["ui:sidebar"]}"#,
                &format!(
                    r#""permissions":["ui:sidebar"],"recommendations":[{{"key":"close_to_tray","reason":"{long}"}}]}}"#
                ),
            ),
        );
        let _ = scan_at(&fx.db, &fx.root);
        set_enabled_at(&fx.db, &fx.root, "cc.notes", true).unwrap();
        let list = scan_at(&fx.db, &fx.root);
        assert!(list[0].fault_note.is_empty(), "{}", list[0].fault_note);
        let reason = &list[0].recommendations[0].reason;
        assert!(reason.chars().count() <= manifest::MAX_REASON_LEN + 1, "{reason}");
        assert!(reason.ends_with('…'));

        // 空理由退回宿主那句通用说明。
        let fx2 = fixture("rec-empty");
        install(
            &fx2,
            "cc.notes",
            &notes_manifest(r#""ui:sidebar""#).replace(
                r#""permissions":["ui:sidebar"]}"#,
                r#""permissions":["ui:sidebar"],"recommendations":[{"key":"close_to_tray"}]}"#,
            ),
        );
        let _ = scan_at(&fx2.db, &fx2.root);
        set_enabled_at(&fx2.db, &fx2.root, "cc.notes", true).unwrap();
        let list = scan_at(&fx2.db, &fx2.root);
        assert!(!list[0].recommendations[0].reason.is_empty());
    }

    /// 写错一个槽位、指错一个视图、或者没声明背后的门，都要在装的时候说清楚。
    #[test]
    fn a_contribution_must_name_a_real_slot_a_real_view_and_its_door() {
        let cases = [
            (
                r#""ui:canvas","ui:sidebar""#,
                r#"{"slot":"chat.toolbar","view":"main"}"#,
                "unknown slot",
            ),
            (
                r#""ui:canvas","ui:sidebar""#,
                r#"{"slot":"chat.header","view":"nope"}"#,
                "does not declare",
            ),
            (
                r#""ui:sidebar""#,
                r#"{"slot":"chat.header","view":"main"}"#,
                "needs the `ui:canvas` permission",
            ),
        ];
        for (perms, contrib, expected) in cases {
            let fx = fixture("contrib-bad");
            let manifest = notes_manifest(perms).replace(
                r#""permissions":["# ,
                &format!(r#""contributions":[{contrib}],"permissions":["#),
            );
            install(&fx, "cc.notes", &manifest);
            let err = scan_at(&fx.db, &fx.root)[0].fault_note.clone();
            assert!(
                err.contains(expected),
                "expected `{expected}` in `{err}` for {contrib}"
            );
        }
    }

    /// 卡 E：`restricted` 是"开着，但只在你圈的范围里"。
    ///
    /// 三件事一起验：圈里的放行、圈外的拒绝（不是警告）、以及"圈只能越画越
    /// 小"——用户不能把一个包自己都没声明的域名塞给它。
    #[test]
    fn a_restricted_http_grant_only_passes_the_circled_hosts() {
        let fx = fixture("scope-http");
        install(
            &fx,
            "cc.notes",
            &notes_manifest(r#""http""#).replace(
                r#""permissions":["http"]}"#,
                r#""permissions":["http","storage"],"http":{"hosts":["https://a.example.com","https://b.example.com"]}}"#,
            ),
        );

        scan_at(&fx.db, &fx.root);

        // No circle yet: the door cannot be restricted, it can only be on.
        let err = set_permission(&fx.db, "cc.notes", "http", "restricted").unwrap_err();
        assert!(err.contains("circle at least one"), "{err}");

        set_scope(&fx.db, "cc.notes", "http", "https://a.example.com", true).unwrap();
        // A host the package never declared is not something the user can hand it.
        let err = set_scope(&fx.db, "cc.notes", "http", "https://evil.example.com", true)
            .unwrap_err();
        assert!(err.contains("not in this extension's declared hosts"), "{err}");
        // And a door with no unit has nothing to circle.
        set_permission(&fx.db, "cc.notes", "storage", "allow").unwrap();
        let err = set_permission(&fx.db, "cc.notes", "storage", "restricted").unwrap_err();
        assert!(err.contains("nothing to circle"), "{err}");

        set_permission(&fx.db, "cc.notes", "http", "restricted").unwrap();
        assert!(
            guard_scoped(&fx.db, "cc.notes", "http", "https://a.example.com:443", "x").is_ok(),
            "the circled host passes"
        );
        let err = guard_scoped(&fx.db, "cc.notes", "http", "https://b.example.com:443", "x")
            .unwrap_err();
        assert!(err.contains("outside it"), "outside is a refusal: {err}");

        // Emptying the circle is refused while the grant is restricted: an on
        // door that can never act is not a state the card can explain.
        let err = set_scope(&fx.db, "cc.notes", "http", "https://a.example.com", false)
            .unwrap_err();
        assert!(err.contains("switch it off"), "{err}");
        set_permission(&fx.db, "cc.notes", "http", "allow").unwrap();
        set_scope(&fx.db, "cc.notes", "http", "https://a.example.com", false).unwrap();
        assert!(scopes_of(&fx.db, "cc.notes", "http").is_empty());
    }

    /// 同一档在聊天门上的意思：只准发给圈里的人。
    #[test]
    fn a_restricted_send_grant_only_reaches_the_circled_conversations() {
        let fx = fixture("scope-peer");
        install(&fx, "cc.notes", &notes_manifest(r#""send:messages:text""#));
        for (peer, name) in [("alice-peer", "alice"), ("bob-peer", "bob")] {
            fx.db
                .execute(
                    "INSERT INTO friends (peer_id, username, public_key, is_accepted, is_incoming, kind)
                     VALUES (?1, ?2, x'00', 1, 0, 'friend')",
                    rusqlite::params![peer, name],
                )
                .unwrap();
        }

        scan_at(&fx.db, &fx.root);

        let err = set_scope(&fx.db, "cc.notes", "send:messages:text", "carol-peer", true)
            .unwrap_err();
        assert!(err.contains("neither a friend nor a group"), "{err}");

        set_scope(&fx.db, "cc.notes", "send:messages:text", "alice-peer", true).unwrap();
        set_permission(&fx.db, "cc.notes", "send:messages:text", "restricted").unwrap();

        assert!(
            guard_scoped(&fx.db, "cc.notes", "send:messages:text", "alice-peer", "x").is_ok(),
            "the circled person receives it"
        );
        let err = guard_scoped(&fx.db, "cc.notes", "send:messages:text", "bob-peer", "x")
            .unwrap_err();
        assert!(err.contains("outside it"), "{err}");
    }

    #[test]
    fn host_chrome_doors_light_their_services() {
        // Cards 32–35: filling host chrome is a door like any other. The L1
        // half opens on install (a panel the user is already looking at), the
        // L3 half waits for an answer — and either one can be taken back.
        let fx = fixture("chrome");
        install(
            &fx,
            "cc.notes",
            &notes_manifest(r#""ui:sidebar","ui:canvas","log","ui:theme","commands""#),
        );
        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(
            list[0].services,
            vec!["log".to_string(), "sidebar".to_string(), "canvas".to_string()],
            "only the L1 doors are open before the user answers"
        );

        set_permission(&fx.db, "cc.notes", "ui:theme", "allow").unwrap();
        let list = scan_at(&fx.db, &fx.root);
        assert!(list[0].services.contains(&"theme".to_string()));

        set_permission(&fx.db, "cc.notes", "ui:canvas", "deny").unwrap();
        let list = scan_at(&fx.db, &fx.root);
        assert!(
            !list[0].services.contains(&"canvas".to_string()),
            "a refused panel does not appear: {:?}",
            list[0].services
        );

        // Card 36: the card also carries the host's ladder, so five asks are
        // read as five asks and not as "the system only has five doors".
        let catalogue = &list[0].catalog;
        assert!(catalogue.len() >= 20, "ladder too short: {}", catalogue.len());
        assert!(catalogue.iter().any(|r| r.name == "clipboard:read"));
        assert!(
            catalogue.iter().all(|r| r.layer.starts_with('l')),
            "every row names its rung"
        );
        // A refused door still sits in the catalogue: it exists, it is off.
        assert!(catalogue.iter().any(|r| r.name == "ui:canvas"));
    }

    #[test]
    fn paperwork_is_read_from_the_folder_not_trusted_from_the_label() {
        let fx = fixture("paper");
        install(&fx, "cc.notes", &notes_manifest(r#""storage""#));
        // No license in the manifest yet: the file alone is what shows up.
        std::fs::write(fx.root.join("cc.notes/LICENSE"), b"MIT License\n").unwrap();
        std::fs::write(fx.root.join("cc.notes/README.md"), b"# Notes\n\nhello\n").unwrap();

        let list = scan_at(&fx.db, &fx.root);
        let e = &list[0];
        assert_eq!(e.license, "");
        assert!(e.license_file, "the LICENSE file must be noticed on its own");
        assert!(e.readme.contains("hello"), "readme was not read: {:?}", e.readme);

        // Now the manifest claims one — the card prints the claim *and* the file.
        let claimed = notes_manifest(r#""storage""#).replace(
            r#""author":"z","#,
            r#""author":"z","license":"MIT","#,
        );
        std::fs::write(fx.root.join("cc.notes/manifest.json"), claimed).unwrap();
        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list[0].license, "MIT");
        assert!(list[0].license_file);
    }

    #[test]
    fn dropped_folder_is_indexed_disabled_with_layers_applied() {
        let fx = fixture("index");
        install(&fx, "cc.notes", &notes_manifest(r#""storage","read:messages""#));

        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list.len(), 1);
        let e = &list[0];
        assert_eq!(e.id, "cc.notes");
        assert_eq!(e.state, "disabled", "a new package never arrives enabled");
        assert!(e.fault_note.is_empty());
        assert_eq!(e.views.len(), 1);
        assert_eq!(e.views[0].container, "sidebar");
        // The layer, not the manifest, decides where each switch starts:
        // storage is the extension's own drawer (usable), history reading waits
        // for one answer.
        assert_eq!(e.permissions[0].name, "read:messages");
        assert_eq!(e.permissions[0].risk, "medium");
        assert_eq!(e.permissions[0].state, "ask");
        assert_eq!(e.permissions[0].layer.as_deref(), Some("l3"));
        assert_eq!(e.permissions[0].default_state, "ask");
        assert_eq!(e.permissions[1].name, "storage");
        assert_eq!(e.permissions[1].risk, "low");
        assert_eq!(e.permissions[1].state, "allow");
        assert_eq!(e.permissions[1].layer.as_deref(), Some("l1"));
        assert_eq!(e.permissions[1].default_state, "allow");

        // Persisted row carries the v2 kind marker, not the legacy one.
        let kind: String = fx
            .db
            .query_row("SELECT ext_kind FROM plugins WHERE id='cc.notes'", &[], |r| r.get(0))
            .unwrap();
        assert_eq!(kind, "extension");
    }

    #[test]
    fn a_defined_but_unbuilt_permission_is_still_refused() {
        // The ladder knows `files:read:any` (L4), but no code backs it yet. A
        // manifest naming it must fault, not silently list a door that never
        // opens — that is the "fake permission" card 7 removed.
        let fx = fixture("unbuilt");
        install(
            &fx,
            "cc.files",
            &notes_manifest(r#""files:read:any""#),
        );
        let e = scan_at(&fx.db, &fx.root).remove(0);
        assert_eq!(e.state, "fault");
        assert!(
            e.fault_note.contains("files:read:any"),
            "the note names the offender: {}",
            e.fault_note
        );
        assert!(e.permissions.is_empty(), "{:?}", e.permissions);
    }

    #[test]
    fn write_and_network_start_denied_not_asked() {
        let fx = fixture("layers");
        // `access:network` only validates alongside a declared room, so this
        // manifest carries one; the point of the test is the default state.
        let m = r#"{"manifest_version":2,"id":"cc.loud","name":"Loud","version":"1.0.0",
            "views":[{"id":"main","title":"Loud","container":"sidebar","entry":"panel.html"}],
            "permissions":["send:messages","access:network"],
            "realtime":{"rooms":["lobby"]}}"#;
        install(&fx, "cc.loud", m);
        let e = scan_at(&fx.db, &fx.root).remove(0);
        assert_eq!(e.state, "disabled", "fault: {}", e.fault_note);
        assert_eq!(e.permissions.len(), 2, "both declared permissions are listed");
        for p in &e.permissions {
            assert_eq!(p.state, "deny", "`{}` must start off", p.name);
            assert_eq!(p.default_state, "deny");
        }
        let write = e.permissions.iter().find(|p| p.name == "send:messages").unwrap();
        assert_eq!(write.layer.as_deref(), Some("l4"));
        let net = e.permissions.iter().find(|p| p.name == "access:network").unwrap();
        assert_eq!(net.layer.as_deref(), Some("l4"));
    }

    #[test]
    fn a_package_turns_on_with_unanswered_doors_and_asks_later() {
        let fx = fixture("enable");
        install(&fx, "cc.notes", &notes_manifest(r#""storage","read:messages""#));
        scan_at(&fx.db, &fx.root);

        // Card 37: `ask` is not a gate in front of the master switch any more.
        // The package turns on; the door asks at the moment it is called.
        let e = scan_at(&fx.db, &fx.root).remove(0);
        let read = e
            .permissions
            .iter()
            .find(|p| p.name == "read:messages")
            .expect("the L3 door is listed");
        assert_eq!(read.state, "ask", "an L3 door starts at ask, by its layer");
        set_enabled_at(&fx.db, &fx.root, "cc.notes", true).unwrap();
        assert_eq!(scan_at(&fx.db, &fx.root)[0].state, "enabled");

        // An `ask` door is still advertised as a service: the call will ask, so
        // the view must be able to make it. A `deny` takes the service away.
        let e = scan_at(&fx.db, &fx.root).remove(0);
        assert!(e.services.contains(&"messages".to_string()), "{:?}", e.services);
        set_permission(&fx.db, "cc.notes", "read:messages", "deny").unwrap();
        let e = scan_at(&fx.db, &fx.root).remove(0);
        assert!(!e.services.contains(&"messages".to_string()), "{:?}", e.services);

        // A rescan keeps the user's choice and their per-permission states.
        let again = scan_at(&fx.db, &fx.root);
        assert_eq!(again[0].state, "enabled");
        let by = |name: &str| {
            again[0]
                .permissions
                .iter()
                .find(|p| p.name == name)
                .unwrap_or_else(|| panic!("`{name}` missing"))
                .state
                .clone()
        };
        assert_eq!(by("storage"), "allow");
        assert_eq!(by("read:messages"), "deny");
    }

    #[test]
    fn a_behaviour_door_can_go_back_to_ask_but_host_chrome_cannot() {
        let fx = fixture("ask");
        install(
            &fx,
            "cc.notes",
            &notes_manifest(r#""storage","ui:theme""#),
        );
        scan_at(&fx.db, &fx.root);
        set_permission(&fx.db, "cc.notes", "ui:theme", "allow").unwrap();
        set_enabled_at(&fx.db, &fx.root, "cc.notes", true).unwrap();

        // Storage is a call: "ask me next time" is a promise the host can keep.
        set_permission(&fx.db, "cc.notes", "storage", "ask").unwrap();
        assert_eq!(
            grant_of(&fx.db, "cc.notes", "storage").as_deref(),
            Some("ask")
        );

        // A theme is a surface, not a call: there is no moment to ask at, so the
        // host refuses rather than leaving a panel nobody can explain.
        let err = set_permission(&fx.db, "cc.notes", "ui:theme", "ask").unwrap_err();
        assert!(err.contains("host chrome"), "{err}");
    }

    #[test]
    fn a_door_at_ask_holds_the_call_and_a_missing_window_means_no() {
        let fx = fixture("guard");
        install(&fx, "cc.notes", &notes_manifest(r#""clipboard:write""#));
        scan_at(&fx.db, &fx.root);
        set_enabled_at(&fx.db, &fx.root, "cc.notes", true).unwrap();

        // L2 starts at `ask`: without a window there is nobody to ask, so the
        // write does not happen and the package is told why.
        let err = guard(&fx.db, "cc.notes", "clipboard:write", "把 3 个字符放进剪贴板")
            .unwrap_err();
        assert!(err.contains("needs an answer"), "{err}");

        set_permission(&fx.db, "cc.notes", "clipboard:write", "allow").unwrap();
        guard(&fx.db, "cc.notes", "clipboard:write", "x").unwrap();

        set_permission(&fx.db, "cc.notes", "clipboard:write", "deny").unwrap();
        assert!(guard(&fx.db, "cc.notes", "clipboard:write", "x")
            .unwrap_err()
            .contains("is denied"));

        // A door the manifest never declared is not askable at all.
        assert!(guard(&fx.db, "cc.notes", "clipboard:read", "x")
            .unwrap_err()
            .contains("has not declared"));
    }

    #[test]
    fn broken_packages_are_listed_as_fault_and_forced_disabled() {
        let fx = fixture("fault");
        install(&fx, "cc.notes", &notes_manifest(r#""storage""#));
        scan_at(&fx.db, &fx.root);
        set_permission(&fx.db, "cc.notes", "storage", "allow").unwrap();
        set_enabled_at(&fx.db, &fx.root, "cc.notes", true).unwrap();

        // The author "updates" the package into a takeover.
        install(&fx, "cc.notes", &notes_manifest(r#""storage""#).replace("\"sidebar\"", "\"window\""));
        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list[0].state, "fault");
        assert!(list[0].fault_note.contains("may never take over the window"));
        assert_eq!(read_state(&fx.db, "cc.notes").as_deref(), Some("disabled"));
    }

    #[test]
    fn folder_name_must_match_the_manifest_id() {
        let fx = fixture("mismatch");
        install(&fx, "wrong-folder", &notes_manifest(r#""storage""#));
        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list[0].state, "fault");
        assert!(list[0].fault_note.contains("does not match manifest id"));
    }

    #[test]
    fn undeclared_permission_and_garbage_state_are_refused() {
        let fx = fixture("perms");
        install(&fx, "cc.notes", &notes_manifest(r#""storage""#));
        scan_at(&fx.db, &fx.root);

        assert!(set_permission(&fx.db, "cc.notes", "read:messages", "allow").is_err());
        assert!(set_permission(&fx.db, "cc.notes", "storage", "yes").is_err());
        assert!(set_enabled_at(&fx.db, &fx.root, "nope.nothing", true).is_err());
    }

    #[test]
    fn grants_for_removed_permissions_are_pruned_and_stale_notes_cleared() {
        let fx = fixture("prune");
        install(&fx, "cc.notes", &notes_manifest(r#""storage","read:messages""#));
        scan_at(&fx.db, &fx.root);
        set_permission(&fx.db, "cc.notes", "read:messages", "allow").unwrap();

        // Author drops the medium-risk permission in the next version.
        install(&fx, "cc.notes", &notes_manifest(r#""storage""#));
        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list[0].permissions.len(), 1);
        let left: i64 = fx
            .db
            .query_row(
                "SELECT COUNT(*) FROM plugin_grants WHERE plugin_id='cc.notes' AND permission='read:messages'",
                &[],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn chrome_doors_land_on_red_and_report_no_ask_option() {
        // `ui:theme` has no act to interrupt, so the card must never offer
        // amber there. A database that still carries `ask` from the older
        // policy is rewritten to `deny` on scan rather than shown as a third
        // colour the row cannot honour.
        let fx = fixture("chrome");
        install(&fx, "cc.notes", &notes_manifest(r#""storage","ui:theme""#));
        fx.db
            .execute(
                "UPDATE plugin_grants SET state='ask' WHERE plugin_id='cc.notes' AND permission='ui:theme'",
                &[],
            )
            .unwrap();
        let list = scan_at(&fx.db, &fx.root);
        let theme = list[0]
            .permissions
            .iter()
            .find(|p| p.name == "ui:theme")
            .expect("ui:theme is declared");
        assert_eq!(theme.state, "deny");
        assert!(!theme.each_time, "a chrome door never asks per call");
        let storage = list[0]
            .permissions
            .iter()
            .find(|p| p.name == "storage")
            .expect("storage is declared");
        assert!(storage.each_time, "a behaviour door can ask every time");
    }

    #[test]
    fn services_report_what_the_user_actually_opened() {
        // The loader's promise: a view is told which services are live *now*,
        // computed from grants rather than from the manifest's wish list.
        let fx = fixture("services");
        install(&fx, "cc.notes", &notes_manifest(r#""storage""#));
        let list = scan_at(&fx.db, &fx.root);
        // Local storage is the one door the layer opens on install, so a notes
        // package can actually remember a draft the moment it is added.
        assert_eq!(list[0].services, vec!["storage".to_string()]);

        // Denying it takes the service away, without touching the manifest.
        set_permission(&fx.db, "cc.notes", "storage", "deny").unwrap();
        let list = scan_at(&fx.db, &fx.root);
        assert!(list[0].services.is_empty());

        // A realtime package advertises the band only with the door open.
        let lobby = format!(
            r#""permissions":["access:network"],"realtime":{{"rooms":["lobby"]}}"#
        );
        let dir = fx.root.join("cc.lobby");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(MANIFEST_FILE),
            format!(
                r#"{{"manifest_version":2,"id":"cc.lobby","name":"L","version":"1.0.0",
                    "views":[{{"id":"main","title":"L","container":"canvas","entry":"p.html"}}],{lobby}}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("p.html"), "<html></html>").unwrap();
        let list = scan_at(&fx.db, &fx.root);
        let e = list.iter().find(|e| e.id == "cc.lobby").unwrap();
        assert!(e.services.is_empty(), "door not opened yet: {:?}", e.services);
        set_permission(&fx.db, "cc.lobby", "access:network", "allow").unwrap();
        let e = scan_at(&fx.db, &fx.root)
            .into_iter()
            .find(|e| e.id == "cc.lobby")
            .unwrap();
        assert_eq!(e.services, vec!["realtime".to_string()]);

        // Card 29: the narrow name for sending text lights the same service as
        // the coarse one. A package that only declares `:text` never gets more
        // than a text line, because that is all the chat service can do.
        let dir = fx.root.join("cc.sayer");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(MANIFEST_FILE),
            r#"{"manifest_version":2,"id":"cc.sayer","name":"S","version":"1.0.0",
                "views":[{"id":"main","title":"S","container":"sidebar","entry":"p.html"}],
                "permissions":["send:messages:text"]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("p.html"), "<html></html>").unwrap();
        let e = scan_at(&fx.db, &fx.root)
            .into_iter()
            .find(|e| e.id == "cc.sayer")
            .unwrap();
        assert!(e.services.is_empty(), "not answered yet: {:?}", e.services);
        set_permission(&fx.db, "cc.sayer", "send:messages:text", "allow").unwrap();
        let e = scan_at(&fx.db, &fx.root)
            .into_iter()
            .find(|e| e.id == "cc.sayer")
            .unwrap();
        assert_eq!(e.services, vec!["chat".to_string()]);
    }

    #[test]
    fn commands_are_indexed_with_trigger_and_reachability() {
        // Card 15: the registry answers "what does this package add to the
        // composer, and would it run right now?" — with the same honesty the
        // room list already has.
        let fx = fixture("cmds");
        let m = r#"{"manifest_version":2,"id":"cc.echo","name":"Echo","version":"1.0.0",
            "views":[{"id":"main","title":"E","container":"sidebar","entry":"panel.html"}],
            "permissions":["storage","commands"],
            "logic":{"entry":"main.wasm","commands":[
                {"id":"echo","title":"回响","description":"repeat what you typed"}]}}"#;
        install(&fx, "cc.echo", m);
        // A real module with the guest ABI (`memory` + `cc_alloc`/`cc_handle`),
        // because enabling loads and validates it — the same contract the
        // runtime enforces.
        let wasm = r#"(module
            (memory (export "memory") 1)
            (func (export "cc_alloc") (param i32) (result i32) (i32.const 0))
            (func (export "cc_handle") (param i32 i32) (result i64) (i64.const 0)))"#;
        std::fs::write(
            fx.root.join("cc.echo").join("main.wasm"),
            wat::parse_str(wasm).unwrap(),
        )
        .unwrap();

        let e = scan_at(&fx.db, &fx.root).remove(0);
        assert_eq!(e.state, "disabled", "{}", e.fault_note);
        assert_eq!(e.commands.len(), 1);
        assert_eq!(e.commands[0].trigger, "/echo");
        assert_eq!(e.commands[0].title, "回响");
        assert_eq!(e.commands[0].description, "repeat what you typed");
        assert!(!e.commands[0].reachable, "off means the command is a promise");
        assert_eq!(e.commands[0].blocked, "not-enabled");

        // Turning the package on makes the same row reachable — no manifest
        // change, no rescanned package needed beyond the usual refresh.
        // Card 35: the `commands` door is L3, so the answer comes first.
        set_permission(&fx.db, "cc.echo", "commands", "allow").unwrap();
        set_enabled_at(&fx.db, &fx.root, "cc.echo", true).unwrap();
        let e = scan_at(&fx.db, &fx.root).remove(0);
        assert_eq!(e.state, "enabled");
        assert!(e.commands[0].reachable);
        assert!(e.commands[0].blocked.is_empty());
    }

    #[test]
    fn a_faulted_package_offers_no_commands_at_all() {
        // A package the host cannot load is a fault line, not a half-filled
        // card: it gets no view rows and no command rows. Better an empty row
        // set than a `/echo` that can only ever fail.
        let fx = fixture("cmdfault");
        let m = r#"{"manifest_version":2,"id":"cc.echo","name":"Echo","version":"1.0.0",
            "views":[{"id":"main","title":"E","container":"window","entry":"panel.html"}],
            "logic":{"entry":"main.wasm","commands":[{"id":"echo","title":"Echo"}]}}"#;
        install(&fx, "cc.echo", m);
        std::fs::write(
            fx.root.join("cc.echo").join("main.wasm"),
            wat::parse_str(r#"(module (memory (export "memory") 1))"#).unwrap(),
        )
        .unwrap();

        let e = scan_at(&fx.db, &fx.root).remove(0);
        assert_eq!(e.state, "fault", "{}", e.fault_note);
        assert!(e.views.is_empty());
        assert!(e.commands.is_empty(), "{:?}", e.commands);
    }

    #[test]
    fn a_theme_pack_is_indexed_with_rgb_triplets_and_reachability() {
        // Card 16: the pack reaches the UI already converted, so the frontend
        // never invents the variable spelling, and it is honest about whether
        // the colours may be worn right now.
        let fx = fixture("theme");
        let m = r##"{"manifest_version":2,"id":"cc.sea","name":"海盐","version":"1.0.0",
            "views":[{"id":"main","title":"S","container":"sidebar","entry":"panel.html"}],
            "permissions":["storage","ui:theme"],
            "theme":{"name":"海盐夜","primary":"#2F6DF6","accent":"#7c5"}}"##;
        install(&fx, "cc.sea", m);

        let e = scan_at(&fx.db, &fx.root).remove(0);
        assert_eq!(e.state, "disabled", "{}", e.fault_note);
        assert_eq!(e.themes.len(), 1, "one legacy pack is indexed as one row");
        let t = &e.themes[0];
        assert_eq!(t.id, "default");
        assert_eq!(t.name, "海盐夜");
        assert_eq!(t.primary, "#2f6df6");
        assert_eq!(t.accent, "#77cc55");
        assert_eq!(t.primary_rgb, "47 109 246");
        assert_eq!(t.accent_rgb, "119 204 85");
        assert!(t.surface.is_empty(), "no surface/ink declared");
        assert!(t.backdrop.is_empty());
        assert!(!t.reachable);
        assert_eq!(t.blocked, "not-enabled");

        // Card 34: repainting is its own door (L3), and it is answered before
        // the switch, like every other `ask` rung.
        set_permission(&fx.db, "cc.sea", "ui:theme", "allow").unwrap();
        set_enabled_at(&fx.db, &fx.root, "cc.sea", true).unwrap();
        let e = scan_at(&fx.db, &fx.root).remove(0);
        let t = &e.themes[0];
        assert!(t.reachable);
        assert!(t.blocked.is_empty());

        // A package without a pack has no theme rows at all — not an empty one.
        let fx2 = fixture("notheme");
        install(&fx2, "cc.notes", &notes_manifest(r#""storage""#));
        assert!(scan_at(&fx2.db, &fx2.root)[0].themes.is_empty());
    }

    #[test]
    fn a_theme_gallery_is_indexed_with_host_derived_palette_and_backdrop() {
        // Card 16 v2: one package may ship several presets; a preset that names
        // its own surface/ink gets the surrounding tokens derived by the host,
        // and the backdrop is a closed token, never CSS.
        let fx = fixture("themes");
        let m = r##"{"manifest_version":2,"id":"cc.themes","name":"主题","version":"1.0.0",
            "views":[{"id":"studio","title":"主题","container":"canvas","entry":"panel.html"}],
            "permissions":["storage","ui:canvas","ui:theme"],
            "themes":[
              {"id":"meteor","name":"流星","primary":"#10A37F","accent":"#8AB4FF",
               "surface":"#0B0D10","ink":"#E6E8EB","backdrop":"meteor"},
              {"id":"paper","name":"纸墨","primary":"#2f6df6","accent":"#7c5cff"}
            ]}"##;
        install(&fx, "cc.themes", m);
        // Themes stay unreachable until the package is enabled AND granted.
        let e = scan_at(&fx.db, &fx.root).remove(0);
        assert_eq!(e.themes.len(), 2);
        assert!(!e.themes[0].reachable);
        assert_eq!(e.themes[0].blocked, "not-enabled");

        set_permission(&fx.db, "cc.themes", "ui:theme", "allow").unwrap();
        set_enabled_at(&fx.db, &fx.root, "cc.themes", true).unwrap();
        let e = scan_at(&fx.db, &fx.root).remove(0);
        let meteor = &e.themes[0];
        assert_eq!(meteor.id, "meteor");
        assert_eq!(meteor.name, "流星");
        assert_eq!(meteor.primary_rgb, "16 163 127");
        assert_eq!(meteor.accent_rgb, "138 180 255");
        assert!(meteor.dark);
        assert_eq!(meteor.surface, "#0b0d10");
        assert_eq!(meteor.surface_rgb, "11 13 16");
        assert_eq!(meteor.ink, "#e6e8eb");
        assert_eq!(meteor.ink_rgb, "230 232 235");
        // Derived tokens are non-empty triplets, distinct from the endpoints.
        for derived in [
            &meteor.surface_alt_rgb,
            &meteor.text_secondary_rgb,
            &meteor.border_rgb,
        ] {
            assert_eq!(derived.split(' ').count(), 3, "{derived}");
        }
        assert_ne!(meteor.surface_alt_rgb, meteor.surface_rgb);
        assert_eq!(meteor.backdrop, "meteor");
        assert!(meteor.reachable);

        let paper = &e.themes[1];
        assert_eq!(paper.id, "paper");
        assert!(paper.surface.is_empty());
        assert!(!paper.dark);
        assert!(paper.backdrop.is_empty());
        assert!(paper.reachable);
    }

    #[test]
    fn non_extension_folders_are_ignored() {
        let fx = fixture("ignore");
        std::fs::create_dir_all(fx.root.join("_archived")).unwrap();
        std::fs::create_dir_all(fx.root.join(".trash")).unwrap();
        std::fs::write(fx.root.join("loose-file.txt"), b"x").unwrap();
        assert!(scan_at(&fx.db, &fx.root).is_empty());
    }

    #[test]
    fn a_browser_style_page_is_served_with_its_own_drawer_inlined() {
        // Card 12, end to end minus the GUI: a package that declared
        // `compat: ["localStorage"]`, a value the page wrote earlier, and the
        // document it gets back on the next open.
        let fx = fixture("compat");
        let manifest = r#"{"manifest_version":2,"id":"cc.web","name":"Web","version":"1.0.0",
            "views":[{"id":"main","title":"W","container":"tab","entry":"page.html"}],
            "permissions":["storage"],"compat":["localStorage"]}"#;
        let dir = fx.root.join("cc.web");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
        std::fs::write(
            dir.join("page.html"),
            "<!doctype html><html><head><script src=\"app.js\"></script></head><body></body></html>",
        )
        .unwrap();
        scan_at(&fx.db, &fx.root);
        set_enabled_at(&fx.db, &fx.root, "cc.web", true).unwrap();
        storage::set(&fx.db, "cc.web", "save", "{\"score\":3}").unwrap();

        let root = fx.root.clone();
        let db = &fx.db;
        let served = serve::serve(
            &root,
            |id| state_of(db, id).as_deref() == Some("enabled"),
            |id| web_compat(db, id),
            "/cc.web/page.html",
        );
        assert!(served.ok());
        let body = String::from_utf8(served.body).unwrap();
        let shim = body.find("cc-compat-local-storage").expect("shim inlined");
        let own = body.find("app.js").expect("page script present");
        assert!(shim < own, "the shim must run first");
        assert!(body.contains("{\\\"score\\\":3}"), "the drawer travels with the page");

        // Taking the drawer away takes the shim away: no silent empty store.
        set_permission(&fx.db, "cc.web", "storage", "deny").unwrap();
        let served = serve::serve(
            &root,
            |id| state_of(db, id).as_deref() == Some("enabled"),
            |id| web_compat(db, id),
            "/cc.web/page.html",
        );
        assert!(!String::from_utf8(served.body)
            .unwrap()
            .contains("cc-compat-local-storage"));
    }

    #[test]
    fn uninstalling_takes_the_folder_the_rows_and_the_drawer() {
        // Card 17: "删掉" has to mean the folder is gone *and* nothing about it
        // is left behind — except the audit line that says it was here.
        let fx = fixture("uninstall");
        install(&fx, "cc.notes", &notes_manifest(r#""storage","read:messages""#));
        scan_at(&fx.db, &fx.root);
        set_permission(&fx.db, "cc.notes", "storage", "allow").unwrap();
        // A drawer entry written while the package ran; the row is all that
        // matters here, so it is inserted directly (storage::set wants it on).
        fx.db.execute(
            "INSERT INTO ext_kv (ext_id, key, value, updated_at) VALUES ('cc.notes', 'draft', 'hello', 0)",
            rusqlite::params![],
        )
        .unwrap();

        let count = |sql: &str| -> i64 { fx.db.query_row(sql, rusqlite::params![], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT count(*) FROM plugins"), 1);
        assert_eq!(count("SELECT count(*) FROM plugin_grants"), 2, "one row per permission");
        assert_eq!(count("SELECT count(*) FROM ext_kv"), 1);

        uninstall_at(&fx.db, &fx.root, "cc.notes").unwrap();

        assert!(!fx.root.join("cc.notes").exists(), "the folder is the point");
        assert_eq!(count("SELECT count(*) FROM plugins"), 0);
        assert_eq!(count("SELECT count(*) FROM plugin_grants"), 0, "grants die with the package");
        assert_eq!(count("SELECT count(*) FROM ext_kv"), 0, "so does the storage drawer");
        assert_eq!(count("SELECT count(*) FROM ext_fingerprints"), 0);
        assert_eq!(
            count("SELECT count(*) FROM plugin_audit WHERE plugin_id = 'cc.notes' AND action = 'uninstall'"),
            1,
            "the trail survives what it describes"
        );
        assert!(scan_at(&fx.db, &fx.root).is_empty(), "and the list is empty");
    }

    #[test]
    fn a_running_package_is_refused_until_it_is_switched_off() {
        // Deleting a folder out from under a loaded guest is a race with no good
        // ending. One refusal, one instruction: switch it off first.
        let fx = fixture("uninstall-run");
        let m = r#"{"manifest_version":2,"id":"cc.echo","name":"Echo","version":"1.0.0",
            "views":[{"id":"main","title":"E","container":"sidebar","entry":"panel.html"}],
            "logic":{"entry":"main.wasm"}}"#;
        install(&fx, "cc.echo", m);
        let wasm = r#"(module
            (memory (export "memory") 1)
            (func (export "cc_alloc") (param i32) (result i32) (i32.const 0))
            (func (export "cc_handle") (param i32 i32) (result i64) (i64.const 0)))"#;
        std::fs::write(fx.root.join("cc.echo").join("main.wasm"), wat::parse_str(wasm).unwrap())
            .unwrap();
        scan_at(&fx.db, &fx.root);
        set_enabled_at(&fx.db, &fx.root, "cc.echo", true).unwrap();

        let err = uninstall_at(&fx.db, &fx.root, "cc.echo").unwrap_err();
        assert!(err.contains("switch the extension off"), "{err}");
        assert!(fx.root.join("cc.echo").exists(), "a refusal changes nothing");

        set_enabled_at(&fx.db, &fx.root, "cc.echo", false).unwrap();
        uninstall_at(&fx.db, &fx.root, "cc.echo").unwrap();
        assert!(!fx.root.join("cc.echo").exists());
    }

    #[test]
    fn uninstall_only_deletes_a_folder_the_host_actually_listed() {
        // The one place in the extension code that calls `remove_dir_all`, so it
        // takes the strictest id: never a path the caller invented, never a
        // neighbour of the package, never something outside the root.
        let fx = fixture("uninstall-scope");
        install(&fx, "cc.notes", &notes_manifest(r#""storage""#));
        scan_at(&fx.db, &fx.root);

        let bad = uninstall_at(&fx.db, &fx.root, "../cc.notes").unwrap_err();
        assert!(bad.contains("not a valid extension id"), "{bad}");
        let ghost = uninstall_at(&fx.db, &fx.root, "cc.ghost").unwrap_err();
        assert!(ghost.contains("no extension"), "{ghost}");
        assert!(fx.root.join("cc.notes").exists());

        std::fs::write(fx.root.join("keep.txt"), b"not a package").unwrap();
        uninstall_at(&fx.db, &fx.root, "cc.notes").unwrap();
        assert!(fx.root.join("keep.txt").exists(), "only the package folder goes");
    }

    #[test]
    fn the_ledger_is_readable_newest_first_and_only_for_one_package() {
        // Card 19: the audit table was write-only for twelve cards. Reading it
        // back is the whole point, so the shape is pinned here: newest first,
        // capped, scoped to one package, and never a path the caller invented.
        let fx = fixture("audit-read");
        let note = |action: &str, detail: &str| {
            fx.db
                .execute(
                    "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
                    &[&"cc.notes", &action, &detail],
                )
                .unwrap();
        };
        note("install", "installed 1.0.0");
        note("net-request", "GET https://example.com/ -> 200");
        note("enable", "switched on");
        fx.db
            .execute(
                "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
                &[&"cc.other", &"install", &"someone else"],
            )
            .unwrap();

        let rows = recent_audit(&fx.db, "cc.notes", 2).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].action, "enable", "newest first");
        assert_eq!(rows[1].action, "net-request");
        assert!(!rows.iter().any(|r| r.detail.contains("someone else")), "one package only");
        assert!(!rows[0].at.is_empty(), "the host stamps when it happened");

        // A page cannot ask for the whole table, and cannot name a path.
        assert_eq!(recent_audit(&fx.db, "cc.notes", 0).unwrap().len(), 1);
        assert_eq!(recent_audit(&fx.db, "cc.notes", 100_000).unwrap().len(), 3);
        let bad = recent_audit(&fx.db, "../cc.notes", 5).unwrap_err();
        assert!(bad.contains("not a valid extension id"), "{bad}");
    }

    /// 开发者模式（本机调试档）：只把「可改档名单」里的 `ask` 变成本机放行，
    /// 关掉开关原样恢复；名单外的门、deny 一概不动，底层存档不被改写。
    #[test]
    fn developer_mode_lifts_only_ask_on_editable_doors() {
        let fx = fixture("devmode");
        // storage 在可改档名单里，read:messages 不在。
        install(
            &fx,
            "cc.notes",
            &notes_manifest(r#""storage","read:messages""#),
        );
        let _ = scan_at(&fx.db, &fx.root);
        fx.db
            .execute(
                "UPDATE plugin_grants SET state='ask' WHERE plugin_id='cc.notes'
                   AND permission IN ('storage','read:messages')",
                &[],
            )
            .unwrap();

        // 开关关着：读到的就是用户选的 ask。
        assert_eq!(grant_of(&fx.db, "cc.notes", "storage").as_deref(), Some("ask"));
        assert_eq!(
            grant_of(&fx.db, "cc.notes", "read:messages").as_deref(),
            Some("ask")
        );

        // 打开：名单内的 storage 本机放行，名单外的 read:messages 仍是 ask。
        crate::user::set_dev_mode(&fx.db, true);
        assert_eq!(grant_of(&fx.db, "cc.notes", "storage").as_deref(), Some("allow"));
        assert_eq!(
            grant_of(&fx.db, "cc.notes", "read:messages").as_deref(),
            Some("ask")
        );
        // 底层存档没被改写。
        assert_eq!(
            stored_grant_of(&fx.db, "cc.notes", "storage").as_deref(),
            Some("ask")
        );
        // 卡片能看出来哪一行是开发者模式放行的。
        let list = scan_at(&fx.db, &fx.root);
        let perms = &list[0].permissions;
        let storage = perms.iter().find(|p| p.name == "storage").unwrap();
        let read = perms.iter().find(|p| p.name == "read:messages").unwrap();
        assert_eq!(storage.state, "ask", "state stays what the user chose");
        assert!(storage.dev_override, "editable ask is lifted locally");
        assert_eq!(read.state, "ask");
        assert!(!read.dev_override, "a door outside the list is never lifted");

        // deny 不受影响：开发者模式不打开被明确拒绝的门。
        set_permission(&fx.db, "cc.notes", "storage", "deny").unwrap();
        assert_eq!(grant_of(&fx.db, "cc.notes", "storage").as_deref(), Some("deny"));
        assert!(!scan_at(&fx.db, &fx.root)[0].permissions.iter()
            .find(|p| p.name == "storage")
            .unwrap()
            .dev_override);

        // 关掉开关：原样恢复。
        set_permission(&fx.db, "cc.notes", "storage", "ask").unwrap();
        crate::user::set_dev_mode(&fx.db, false);
        assert_eq!(grant_of(&fx.db, "cc.notes", "storage").as_deref(), Some("ask"));
        assert!(!scan_at(&fx.db, &fx.root)[0].permissions.iter()
            .find(|p| p.name == "storage")
            .unwrap()
            .dev_override);
    }
}
