//! v2 extension registry commands (card 2).
//!
//! Every mutation returns the freshly scanned list: the UI never patches its
//! own copy of the truth, so a rejected write (unresolved permission, broken
//! package) cannot leave the screen describing a state the host does not have.

use std::sync::Arc;

use tauri::State;

use crate::account::AccountManager;
use crate::ext::{self, ExtensionEntry};

#[tauri::command]
pub fn list_extensions(mgr: State<'_, Arc<AccountManager>>) -> Result<Vec<ExtensionEntry>, String> {
    let state = mgr.current();
    let list = ext::scan(&state.db);
    // Keep the event snapshot warm: a folder dropped in while the app runs is
    // picked up here, before the user ever opens the settings page again.
    ext::runtime::refresh(&state.db, &ext::extensions_root());
    Ok(list)
}

/// Card 37: answer a door that is set to `ask`, at the moment it was called.
///
/// `allow` = this once, `always` = stop asking for this door, anything else = no.
/// The waiting call resumes either way; no answer within two minutes counts as
/// no, so a package is never parked forever behind a closed window.
#[tauri::command(async)]
pub fn answer_permission_ask(id: u64, verdict: String) -> Result<(), String> {
    ext::answer_ask(id, verdict.trim().to_ascii_lowercase().as_str())
}

/// Storage commands (card 6). The extension id is supplied by the *host*
/// (ExtensionFrame knows which package owns the frame), and the backend
/// re-checks state + grant on every call: a frame cannot promote itself.
#[tauri::command(async)]
pub fn ext_storage_get(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    key: String,
) -> Result<Option<String>, String> {
    ext::storage::get(&mgr.current().db, &id, &key)
}

#[tauri::command(async)]
pub fn ext_storage_set(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    key: String,
    value: String,
) -> Result<(), String> {
    ext::storage::set(&mgr.current().db, &id, &key, &value)
}

#[tauri::command(async)]
pub fn ext_storage_delete(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    key: String,
) -> Result<bool, String> {
    ext::storage::delete(&mgr.current().db, &id, &key)
}

#[tauri::command(async)]
pub fn ext_storage_keys(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
) -> Result<Vec<String>, String> {
    ext::storage::keys(&mgr.current().db, &id)
}

#[tauri::command]
pub fn set_extension_enabled(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    enabled: bool,
) -> Result<Vec<ExtensionEntry>, String> {
    let state = mgr.current();
    ext::set_enabled(&state.db, &id, enabled)?;
    Ok(ext::scan(&state.db))
}

/// Install one extension from a `.zip` (card 7). Everything about the archive
/// is decided in `ext::install` before a byte lands; this command only wires
/// it to the running account and re-indexes the result, so the screen shows
/// what the host actually has.
#[tauri::command]
pub fn install_extension_zip(
    mgr: State<'_, Arc<AccountManager>>,
    path: String,
    replace: Option<bool>,
) -> Result<Vec<ExtensionEntry>, String> {
    let state = mgr.current();
    let root = ext::extensions_root();
    let zip = std::path::Path::new(&path);
    if replace.unwrap_or(false) {
        ext::install::install_with(&state.db, zip, &root, ext::install::DEFAULT_LIMITS, true)
            .map_err(|e| e.to_string())?;
    } else {
        ext::install::install_from_zip(&state.db, zip, &root).map_err(|e| e.to_string())?;
    }
    ext::runtime::refresh(&state.db, &root);
    Ok(ext::scan(&state.db))
}

/// One outbound HTTP request for a view (card 18).
///
/// The `id` comes from the frame's prop, never from the page, exactly like
/// storage. Every gate (enabled, `http` granted, host allowlisted, method,
/// caps, budget) is decided in `ext::net` before a socket opens, and every
/// attempt — refused or not — leaves an audit line.
///
/// `spawn_blocking` on purpose: this call may sit in a 10-second timeout, and
/// the async runtime is not the place to wait for a webhook.
#[tauri::command]
pub async fn ext_http_request(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    url: String,
    method: Option<String>,
    headers: Option<std::collections::HashMap<String, String>>,
    body: Option<String>,
) -> Result<ext::net::Response, String> {
    let state = mgr.current();
    let method = method.unwrap_or_else(|| "GET".to_string());
    let headers = headers.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        ext::net::request(&state.db, &id, &method, &url, headers, body)
    })
    .await
    .map_err(|e| format!("request task failed: {e}"))?
}

/// Where extensions live, so the UI can open the folder instead of telling
/// the user to find it themselves.
#[tauri::command]
pub fn extensions_dir() -> String {
    ext::extensions_root().display().to_string()
}

/// Remove a package (card 17): folder, grants, storage drawer, cached guest.
///
/// The index is re-scanned and returned, same as every other mutation: the
/// screen only ever shows a list the host just built. Refused while enabled —
/// the UI turns it off first.
#[tauri::command]
pub fn uninstall_extension(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
) -> Result<Vec<ExtensionEntry>, String> {
    let state = mgr.current();
    ext::uninstall(&state.db, &id)?;
    Ok(ext::scan(&state.db))
}

/// The host's own ledger for one package (card 19): the last few things it
/// did on the package's behalf, refusals included. Read-only.
#[tauri::command]
pub fn extension_audit(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    limit: Option<usize>,
) -> Result<Vec<ext::AuditLine>, String> {
    let state = mgr.current();
    ext::recent_audit(&state.db, &id, limit.unwrap_or(5))
}

/// Safe mode: a view that fails to become ready (timeout / load error) reports
/// one strike. Three consecutive strikes disable the package and leave an
/// audit line, so one broken extension can never keep breaking the client.
#[tauri::command]
pub fn ext_report_failure(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
) -> Result<bool, String> {
    let state = mgr.current();
    let key = format!("ext_fail:{id}");
    let n = crate::user::get_setting(&state.db, &key)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0)
        + 1;
    if n >= 3 {
        let _ = crate::user::set_setting(&state.db, &key, "0");
        ext::set_enabled(&state.db, &id, false)?;
        let _ = state.db.execute(
            "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, 'safe-mode', '连续 3 次启动失败，已自动禁用')",
            rusqlite::params![id],
        );
        Ok(true)
    } else {
        let _ = crate::user::set_setting(&state.db, &key, &n.to_string());
        Ok(false)
    }
}

/// A view reached `cc:ready`: clear its consecutive-failure counter.
#[tauri::command]
pub fn ext_report_ok(mgr: State<'_, Arc<AccountManager>>, id: String) {
    let state = mgr.current();
    let _ = crate::user::set_setting(&state.db, &format!("ext_fail:{id}"), "0");
}

/// One-click revoke: close every permission door of a package (all grants
/// become `deny`). The package stays installed; it simply cannot act until
/// the user re-opens specific doors.
#[tauri::command]
pub fn ext_revoke_all(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
) -> Result<Vec<ExtensionEntry>, String> {
    let state = mgr.current();
    state
        .db
        .execute(
            "UPDATE plugin_grants SET state = 'deny' WHERE plugin_id = ?1",
            rusqlite::params![id],
        )
        .map_err(|e| e.to_string())?;
    let _ = state.db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, 'revoke-all', '所有权限已撤销')",
        rusqlite::params![id],
    );
    Ok(ext::scan(&state.db))
}

// ---------------------------------------------------------------------------
// Realtime band (card 8). Called by a view, never by the wasm guest.
// ---------------------------------------------------------------------------

/// Open a declared room: presence starts going out, frames start arriving.
#[tauri::command]
pub async fn ext_net_join(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    room: String,
) -> Result<(), String> {
    let state = mgr.current();
    ext::channel::join(&state, &id, &room).await
}

/// Close a room. Idempotent: unmounting a view that never joined is fine.
#[tauri::command]
pub async fn ext_net_leave(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    room: String,
) -> Result<(), String> {
    let state = mgr.current();
    ext::channel::leave(&state, &id, &room).await
}

/// One frame. Returns how many friends it reached (0 = an error, not a quiet
/// success: the view should show "nobody is here", not pretend it sent).
#[tauri::command]
pub async fn ext_net_send(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    room: String,
    payload: String,
) -> Result<usize, String> {
    let state = mgr.current();
    ext::channel::send_frame(&state, &id, &room, &payload).await
}

/// One message into the conversation the view was opened in (card 10).
/// Attribution, target validation and the 2 s / 20-per-minute budget all live
/// in `ext::chat`; this is only the door.
#[tauri::command]
pub async fn ext_chat_send(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    id: String,
    chat_id: String,
    chat_type: String,
    text: String,
) -> Result<crate::messaging::MessageRow, String> {
    let state = mgr.current();
    crate::ext::chat::send(&state, &app, &id, &chat_id, &chat_type, &text).await
}

/// Card 21: one desktop notice. The title is the host's, the budget is the
/// host's, and the ledger keeps the length rather than the text.
/// Card 22: put text on the system clipboard, and take it back after a minute
/// unless something else replaced it. Returns the character count so the UI can
/// say what happened — a clipboard write is never silent.
#[tauri::command(async)]
pub fn ext_clipboard_write(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    text: String,
) -> Result<usize, String> {
    let state = mgr.current();
    let mut board = crate::ext::clipboard::System;
    let placed = crate::ext::clipboard::write(&state.db, &id, &mut board, &text)?;
    let chars = placed.text.chars().count();
    crate::ext::clipboard::schedule_take_back(placed);
    Ok(chars)
}

/// Card 23: ask the user, in a native dialog, for one file.
///
/// The door is checked **before** the dialog opens: a package the user has not
/// allowed cannot make a file chooser appear. The dialog's answer is turned into
/// a handle inside `ext::files`; the path never crosses to the view.
#[tauri::command]
pub async fn ext_file_pick(
    app: tauri::AppHandle,
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    purpose: Option<String>,
) -> Result<Option<serde_json::Value>, String> {
    let state = mgr.current();
    ext::files::check_door(&state.db, &id)?;

    let title: String = purpose
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    let title = if title.trim().is_empty() {
        format!("Pick a file for `{id}`")
    } else {
        format!("{} — for `{id}`", title.trim())
    };

    let picked = tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        app.dialog().file().set_title(&title).blocking_pick_file()
    })
    .await
    .map_err(|e| format!("the file dialog failed: {e}"))?;

    let Some(path) = picked else {
        return Ok(None); // cancelled: not an error, and nothing is remembered
    };
    let path = path
        .into_path()
        .map_err(|e| format!("the file dialog returned no path: {e}"))?;
    ext::files::pick(&state.db, &id, &path).map(Some)
}

/// Card 23: read one picked file. Text only, one MiB per read.
#[tauri::command(async)]
pub fn ext_file_read(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    handle: String,
) -> Result<ext::files::ReadOut, String> {
    ext::files::read(&mgr.current().db, &id, &handle)
}

/// Card 24: write text to a destination the user names in a native save dialog.
///
/// The save dialog is the overwrite question: if the file exists, the operating
/// system asks before anything is replaced, and this command only runs after the
/// user has answered. The view supplies a suggested name, never a path.
#[tauri::command]
pub async fn ext_file_save(
    app: tauri::AppHandle,
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    text: String,
    suggested_name: Option<String>,
) -> Result<Option<serde_json::Value>, String> {
    let state = mgr.current();
    ext::files::check_write_door(&state.db, &id)?;

    let suggested: String = suggested_name
        .unwrap_or_else(|| "note.txt".to_string())
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(80)
        .collect();
    let title = format!("Save a file for `{id}`");

    let picked = tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        app.dialog()
            .file()
            .set_title(&title)
            .set_file_name(&suggested)
            .blocking_save_file()
    })
    .await
    .map_err(|e| format!("the save dialog failed: {e}"))?;

    let Some(path) = picked else {
        return Ok(None); // cancelled
    };
    let path = path
        .into_path()
        .map_err(|e| format!("the save dialog returned no path: {e}"))?;
    ext::files::save(&state.db, &id, &path, &text).map(Some)
}

/// Card 25: the folders this package may reach, for the settings list. Paths are
/// shown to the *user*; the view only ever sees aliases.
#[tauri::command]
pub fn ext_folder_list(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
) -> Result<Vec<ext::folders::Folder>, String> {
    ext::folders::list(&mgr.current().db, &id)
}

/// Card 25: add one folder, chosen in a native directory picker.
#[tauri::command]
pub async fn ext_folder_add(
    app: tauri::AppHandle,
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
) -> Result<Option<ext::folders::Folder>, String> {
    let state = mgr.current();
    if ext::grant_of(&state.db, &id, "files:read:common").as_deref() == Some("deny") {
        return Err("permission `files:read:common` is denied".into());
    }
    let title = format!("Choose a folder `{id}` may read");

    let picked = tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        app.dialog().file().set_title(&title).blocking_pick_folder()
    })
    .await
    .map_err(|e| format!("the folder dialog failed: {e}"))?;

    let Some(path) = picked else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|e| format!("the folder dialog returned no path: {e}"))?;
    ext::folders::add(&state.db, &id, &path, "read").map(Some)
}

/// Card 31: send one picture the user picked into the conversation on screen.
#[tauri::command]
pub async fn ext_chat_send_media(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    id: String,
    chat_id: String,
    chat_type: String,
    handle: String,
) -> Result<crate::files::TransferInfo, String> {
    let state = mgr.current();
    crate::ext::chat::send_media(&state, &app, &id, &chat_id, &chat_type, &handle).await
}

/// Card 30: the user allows exactly one clipboard read, for the next minute.
/// Returns the ticket's lifetime so the UI can count down.
#[tauri::command]
pub fn ext_clipboard_allow_read(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
) -> Result<u64, String> {
    let db = &mgr.current().db;
    if crate::ext::state_of(db, &id).as_deref() != Some("enabled") {
        return Err(format!("extension `{id}` is not enabled"));
    }
    if crate::ext::grant_of(db, &id, "clipboard:read").as_deref() == Some("deny") {
        return Err("permission `clipboard:read` is denied".into());
    }
    Ok(crate::ext::clipboard::mint_read(&id))
}

/// Card 30: one clipboard read against an unspent ticket. Text only.
#[tauri::command(async)]
pub fn ext_clipboard_read(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
) -> Result<crate::ext::clipboard::ReadOut, String> {
    let mut board = crate::ext::clipboard::System;
    crate::ext::clipboard::read(
        &mgr.current().db,
        &id,
        &mut board,
        std::time::Instant::now(),
    )
}

/// Card 27: the newest text messages of the conversation this view was opened
/// in. The target comes from the frame's context; the backend re-checks it.
#[tauri::command(async)]
pub fn ext_messages_read(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    chat_id: String,
    chat_type: String,
    limit: Option<usize>,
) -> Result<Vec<crate::ext::messages::ReadMessage>, String> {
    crate::ext::messages::read(
        &mgr.current().db,
        &id,
        &chat_id,
        &chat_type,
        limit.unwrap_or(30),
    )
}

/// Card 28: pictures and files already shown in this conversation, thumbnails
/// only. The full bytes need `files:read:picked`.
#[tauri::command(async)]
pub fn ext_messages_media(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    chat_id: String,
    chat_type: String,
    limit: Option<usize>,
) -> Result<Vec<crate::ext::messages::ReadMedia>, String> {
    crate::ext::messages::read_media(
        &mgr.current().db,
        &id,
        &chat_id,
        &chat_type,
        limit.unwrap_or(20),
    )
}

/// Card 26: upgrade a handed-over folder to writable (same alias, same row).
#[tauri::command]
pub async fn ext_folder_make_writable(
    app: tauri::AppHandle,
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    alias: String,
) -> Result<Option<ext::folders::Folder>, String> {
    let state = mgr.current();
    if ext::grant_of(&state.db, &id, "files:write:common").as_deref() == Some("deny") {
        return Err("permission `files:write:common` is denied".into());
    }
    // Re-picking the same folder in the dialog is what "the user said yes to
    // writing here" means; the alias only tells us which row to compare with.
    let rows = ext::folders::list(&state.db, &id)?;
    let row = rows
        .into_iter()
        .find(|f| f.alias == alias)
        .ok_or_else(|| format!("unknown folder `{alias}`"))?;
    let title = format!("Choose `{}` again to allow writing", row.name);

    let picked = tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        app.dialog().file().set_title(&title).blocking_pick_folder()
    })
    .await
    .map_err(|e| format!("the folder dialog failed: {e}"))?;

    let Some(path) = picked else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|e| format!("the folder dialog returned no path: {e}"))?;
    let real = path
        .canonicalize()
        .map_err(|e| format!("cannot open that folder: {e}"))?;
    if real.to_string_lossy() != row.path {
        return Err("that is a different folder".into());
    }
    ext::folders::add(&state.db, &id, &real, "write").map(Some)
}

/// Card 26: write one text file inside a writable folder.
#[tauri::command(async)]
pub fn ext_dir_write(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    folder: String,
    path: String,
    text: String,
) -> Result<serde_json::Value, String> {
    ext::folders::write_file(&mgr.current().db, &id, &folder, &path, &text)
}

/// Card 25: take a folder back.
#[tauri::command]
pub fn ext_folder_remove(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    alias: String,
) -> Result<(), String> {
    ext::folders::remove(&mgr.current().db, &id, &alias)
}

/// Card 25: list one level of a handed-over folder.
#[tauri::command(async)]
pub fn ext_dir_list(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    folder: String,
    path: String,
) -> Result<Vec<ext::folders::Entry>, String> {
    ext::folders::list_dir(&mgr.current().db, &id, &folder, &path)
}

/// Card 25: read one text file inside a handed-over folder.
#[tauri::command(async)]
pub fn ext_dir_read(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    folder: String,
    path: String,
) -> Result<serde_json::Value, String> {
    ext::folders::read_file(&mgr.current().db, &id, &folder, &path)
}

#[tauri::command(async)]
pub fn ext_notify(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    id: String,
    text: String,
) -> Result<(), String> {
    let state = mgr.current();
    crate::ext::notify::send(&app, &state.db, &id, &text)
}

#[tauri::command]
pub fn set_extension_permission(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    permission: String,
    state: String,
) -> Result<Vec<ExtensionEntry>, String> {
    let app = mgr.current();
    ext::set_permission(&app.db, &id, &permission, &state)?;
    // A permission change can stop (or resume) event delivery, so the
    // subscription snapshot is rebuilt right here.
    ext::runtime::refresh(&app.db, &ext::extensions_root());
    Ok(ext::scan(&app.db))
}

/// Add or remove one item of a `restricted` grant's circle (卡 E).
///
/// The card calls this once per tick and once per untick; the returned list is
/// the redrawn surface, same as every other permission edit.
#[tauri::command]
pub fn set_extension_scope(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    permission: String,
    scope: String,
    present: bool,
) -> Result<Vec<ExtensionEntry>, String> {
    let app = mgr.current();
    ext::set_scope(&app.db, &id, &permission, &scope, present)?;
    ext::runtime::refresh(&app.db, &ext::extensions_root());
    Ok(ext::scan(&app.db))
}

// ---------------------------------------------------------------------------
// Developer tools (card 13)
// ---------------------------------------------------------------------------

/// One line from a view's own log. Only an *enabled* package may write: a
/// disabled one has no frame on screen, so a line from it would be a stranger's
/// note in someone else's notebook. Throttling and bounds live in `ext::dev`.
///
/// Card 32 adds the door: `log` is L1 (a drawer the host keeps for it), but it
/// is still a door. A refused package's lines are dropped rather than buffered —
/// a queue would be the same promise with a delay.
#[tauri::command]
pub fn ext_log(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    level: String,
    text: String,
) -> Result<(), String> {
    let db = &mgr.current().db;
    if ext::state_of(db, &id).as_deref() != Some("enabled") {
        return Ok(());
    }
    if ext::grant_of(db, &id, "log").as_deref() != Some("allow") {
        return Ok(());
    }
    ext::dev::record(&id, &level, &text);
    Ok(())
}

/// The last lines this package wrote, oldest first. Read-only and harmless:
/// the buffer holds nothing but that package's own messages.
#[tauri::command]
pub fn ext_logs(id: String) -> Vec<ext::dev::LogLine> {
    ext::dev::read(&id)
}

#[tauri::command]
pub fn ext_logs_clear(id: String) {
    ext::dev::clear(&id);
}

/// Fingerprint of the package folder. The view polls it every couple of
/// seconds and offers a reload when it moves — "save → see", without a
/// watcher thread per extension.
#[tauri::command]
pub fn ext_stamp(id: String) -> Result<String, String> {
    let dir = ext::extension_dir(&id);
    if !dir.is_dir() {
        return Err(format!("`{id}` 没装在这台机器上"));
    }
    Ok(ext::dev::signature(&dir))
}

// ---------------------------------------------------------------------------
// Remote collaboration doors (`screen:capture`, `input:control`)
// ---------------------------------------------------------------------------

/// Start or stop a screen share. Starting always raises a host-owned
/// confirmation; stopping never asks.
#[tauri::command(async)]
pub fn ext_desktop_share(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    on: bool,
) -> Result<ext::desktop::Status, String> {
    let db = &mgr.current().db;
    ext::desktop::share(db, &id, on)
}

/// One JPEG snapshot for an active share. Clamps width and quality host-side.
#[tauri::command(async)]
pub fn ext_desktop_capture(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    width: Option<u32>,
    quality: Option<u8>,
) -> Result<ext::desktop::CaptureResult, String> {
    let db = &mgr.current().db;
    ext::desktop::capture(db, &id, width, quality)
}

/// Grant one collaborator a short control lease (host confirmation required).
#[tauri::command(async)]
pub fn ext_desktop_grant(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    peer: String,
    label: Option<String>,
    seconds: Option<u32>,
) -> Result<ext::desktop::LeaseInfo, String> {
    let db = &mgr.current().db;
    ext::desktop::grant(db, &id, &peer, label.as_deref(), seconds)
}

/// Revoke the control lease but keep the screen share running.
#[tauri::command(async)]
pub fn ext_desktop_revoke(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
) -> Result<ext::desktop::Status, String> {
    let db = &mgr.current().db;
    ext::desktop::revoke(db, &id)
}

/// Inject one validated batch of input events under an active lease token.
#[tauri::command(async)]
pub fn ext_desktop_input(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
    token: String,
    events: serde_json::Value,
) -> Result<ext::desktop::InputAck, String> {
    let db = &mgr.current().db;
    ext::desktop::input(db, &id, &token, &events)
}

/// Host-owned status bar poll: reads runtime state only, no permission check.
#[tauri::command]
pub fn ext_desktop_status(id: String) -> ext::desktop::Status {
    ext::desktop::status(&id)
}

/// Host-owned kill switch: stop the share and revoke any lease at once.
#[tauri::command(async)]
pub fn ext_desktop_stop(
    mgr: State<'_, Arc<AccountManager>>,
    id: String,
) -> Result<ext::desktop::Status, String> {
    let db = &mgr.current().db;
    ext::desktop::stop(db, &id)
}
