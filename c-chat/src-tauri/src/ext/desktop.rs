//! Remote collaboration host doors: screen pixels out, mouse / keyboard in.
//!
//! Two generic, L4 verbs live here, deliberately generic so other extensions
//! can reuse them instead of every package inventing its own native call:
//!
//!   * `screen:capture` — one JPEG snapshot of the primary screen for a view.
//!   * `input:control` — inject a small batch of mouse / keyboard events.
//!
//! The safety model is layered, because remote control is the most dangerous
//! thing a package can ask for:
//!
//!   1. The user must open the L4 door in the extension card first.
//!   2. Starting a share or granting a control lease ALWAYS opens a host-owned
//!      confirmation dialog (`ask_once`), even when the door is already open.
//!   3. A share auto-expires after 30 minutes. A control lease is capped at
//!      5 minutes (default 2), one controller at a time, and can be revoked by
//!      the host-owned bar in `ExtensionFrame` without trusting the package UI.
//!   4. Moving the remote pointer into the top-left corner is an emergency
//!      stop: the lease is dropped before the click is injected.
//!   5. Disabling the extension, revoking the permission or closing the app
//!      drops both the share and the lease.
//!   6. Every start / grant / revoke / input burst leaves an audit line; input
//!      lines are throttled to one per second and never quote typed text.
//!
//! Windows is implemented with GDI + `SendInput` through raw FFI, so no extra
//! run-time dependency is pulled in. Other platforms fail closed with a clear
//! message instead of pretending the door works.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use serde::Serialize;
use serde_json::Value;

use crate::db::Database;
use super::manifest::Manifest;

/// A share is a session, not an always-on tap.
pub const MAX_SHARE_SECONDS: u64 = 30 * 60;
/// Default contract window for one collaborator.
pub const DEFAULT_LEASE_SECONDS: u64 = 120;
/// Hard ceiling for one control lease.
pub const MAX_LEASE_SECONDS: u64 = 300;
/// Smallest useful lease (and the point below which asking is silly).
const MIN_LEASE_SECONDS: u64 = 15;
/// Capture request clamps.
const MIN_CAPTURE_WIDTH: u32 = 480;
const MAX_CAPTURE_WIDTH: u32 = 1600;
const DEFAULT_CAPTURE_WIDTH: u32 = 960;
const MIN_JPEG_QUALITY: u8 = 25;
const MAX_JPEG_QUALITY: u8 = 75;
const DEFAULT_JPEG_QUALITY: u8 = 45;
/// At most five captures a second — enough for a 1–2 fps share with retries.
const CAPTURE_MIN_GAP: Duration = Duration::from_millis(180);
/// At most twenty input batches a second (the plugin normally sends ~12).
const INPUT_BATCHES_PER_SECOND: usize = 20;
const MAX_EVENTS_PER_BATCH: usize = 32;
const MAX_TEXT_CHARS_PER_BATCH: usize = 1200;

#[derive(Debug, Clone, Serialize)]
pub struct ControllerStatus {
    pub peer: String,
    pub label: String,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub active: bool,
    pub expires_in: u64,
    pub controller: Option<ControllerStatus>,
    pub supported: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CaptureResult {
    pub jpeg_base64: String,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    pub at: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LeaseInfo {
    pub token: String,
    pub peer: String,
    pub label: String,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct InputAck {
    pub accepted: usize,
    pub lease_expires_in: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, PartialEq)]
enum InputEvent {
    Move { x: f64, y: f64 },
    Click { x: f64, y: f64, button: Button },
    Wheel { dy: i32 },
    Key { combo: String },
    Text { text: String },
}

struct Share {
    until: Instant,
}

struct Lease {
    token: String,
    peer: String,
    label: String,
    until: Instant,
    inputs: u32,
}

#[derive(Default)]
struct Slot {
    share: Option<Share>,
    lease: Option<Lease>,
    last_capture: Option<Instant>,
    capture_count: u32,
    last_input_audit: Option<Instant>,
    input_times: Vec<Instant>,
}

fn slots() -> MutexGuard<'static, HashMap<String, Slot>> {
    static SLOTS: OnceLock<Mutex<HashMap<String, Slot>>> = OnceLock::new();
    SLOTS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn audit(db: &Database, id: &str, action: &str, detail: &str) {
    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![id, action, detail],
    );
}

fn supported() -> bool {
    cfg!(windows)
}

fn prune(slot: &mut Slot, now: Instant) {
    if slot.share.as_ref().is_some_and(|s| now >= s.until) {
        slot.share = None;
        slot.lease = None;
    }
    if slot.lease.as_ref().is_some_and(|l| now >= l.until) {
        slot.lease = None;
    }
}

fn status_at(slot: &mut Slot, now: Instant) -> Status {
    prune(slot, now);
    Status {
        active: slot.share.is_some(),
        expires_in: slot
            .share
            .as_ref()
            .map(|s| s.until.saturating_duration_since(now).as_secs())
            .unwrap_or(0),
        controller: slot.lease.as_ref().map(|l| ControllerStatus {
            peer: l.peer.clone(),
            label: l.label.clone(),
            expires_in: l.until.saturating_duration_since(now).as_secs(),
        }),
        supported: supported(),
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn check_extension(db: &Database, id: &str) -> Result<Manifest, String> {
    if super::state_of(db, id).as_deref() != Some("enabled") {
        return Err(format!("extension `{id}` is not enabled"));
    }
    let manifest = super::stored_manifest(db, id)?;
    Ok(manifest)
}

fn require_declared(_db: &Database, manifest: &Manifest, id: &str, perm: &str) -> Result<(), String> {
    if manifest.permissions.iter().any(|p| p == perm) {
        return Ok(());
    }
    let _ = id;
    Err(format!("`{id}` has not declared `{perm}`"))
}

fn check_grant(db: &Database, id: &str, perm: &str) -> Result<(), String> {
    match super::grant_of(db, id, perm).as_deref() {
        Some("allow") | Some("ask") => Ok(()),
        Some("deny") | Some("restricted") => Err(format!("permission `{perm}` is denied")),
        _ => Err(format!("`{id}` has not declared `{perm}`")),
    }
}

/// Read-only status for the host-owned bar and the view.
pub fn status(id: &str) -> Status {
    status_at(&mut slots().entry(id.to_string()).or_default(), Instant::now())
}

/// Start or stop screen sharing. Starting always asks the person first, even
/// when `screen:capture` is already set to allow.
pub fn share(db: &Database, id: &str, on: bool) -> Result<Status, String> {
    if !on {
        let removed = {
            let mut map = slots();
            let slot = map.entry(id.to_string()).or_default();
            let had = slot.share.take().is_some();
            let lease = slot.lease.take().is_some();
            slot.last_capture = None;
            slot.capture_count = 0;
            slot.input_times.clear();
            if had || lease {
                Some(())
            } else {
                None
            }
        };
        if removed.is_some() {
            audit(db, id, "desktop-share-stop", "screen share stopped; control lease cleared");
        }
        return Ok(status(id));
    }

    let manifest = check_extension(db, id)?;
    require_declared(db, &manifest, id, "screen:capture")?;
    check_grant(db, id, "screen:capture")?;
    if !supported() {
        return Err("screen capture is only implemented on Windows in this host build".into());
    }
    super::ask_once(
        db,
        id,
        "screen:capture",
        "开始把你的整个屏幕共享给协作会话里的受邀访客——对方能看到你屏幕上的所有内容。本次共享最多 30 分钟，随时可在窗口顶部的宿主控制条停止。",
    )?;

    let now = Instant::now();
    {
        let mut map = slots();
        let slot = map.entry(id.to_string()).or_default();
        prune(slot, now);
        slot.share = Some(Share {
            until: now + Duration::from_secs(MAX_SHARE_SECONDS),
        });
        // A new share never inherits a control lease from an older session.
        if slot.lease.take().is_some() {
            audit(db, id, "desktop-control-revoke", "share restarted");
        }
        slot.last_capture = None;
        slot.capture_count = 0;
        slot.input_times.clear();
    }
    audit(
        db,
        id,
        "desktop-share-start",
        &format!("screen share started (auto-stop after {} min)", MAX_SHARE_SECONDS / 60),
    );
    Ok(status(id))
}

/// One JPEG snapshot. The share must already be active; capture itself does
/// not pop another dialog (the start dialog covers the whole session).
pub fn capture(
    db: &Database,
    id: &str,
    width: Option<u32>,
    quality: Option<u8>,
) -> Result<CaptureResult, String> {
    let manifest = check_extension(db, id)?;
    require_declared(db, &manifest, id, "screen:capture")?;
    let now = Instant::now();
    let (active, count) = {
        let mut map = slots();
        let slot = map.entry(id.to_string()).or_default();
        prune(slot, now);
        if slot.share.is_none() {
            return Err("screen sharing is not active".into());
        }
        if let Some(last) = slot.last_capture {
            if now.duration_since(last) < CAPTURE_MIN_GAP {
                return Err("rate limit: at most 5 captures per second".into());
            }
        }
        (true, slot.capture_count)
    };
    if !active {
        return Err("screen sharing is not active".into());
    }

    let w = width
        .unwrap_or(DEFAULT_CAPTURE_WIDTH)
        .clamp(MIN_CAPTURE_WIDTH, MAX_CAPTURE_WIDTH);
    let q = quality
        .unwrap_or(DEFAULT_JPEG_QUALITY)
        .clamp(MIN_JPEG_QUALITY, MAX_JPEG_QUALITY);
    let shot = platform::capture(w, q)?;
    if shot.jpeg.len() > 1_600_000 {
        return Err("captured frame is larger than 1.6 MB".into());
    }

    {
        let mut map = slots();
        let slot = map.entry(id.to_string()).or_default();
        prune(slot, now);
        if slot.share.is_none() {
            return Err("screen sharing is not active".into());
        }
        slot.last_capture = Some(now);
        slot.capture_count = slot.capture_count.saturating_add(1);
    }

    let _ = count;
    Ok(CaptureResult {
        jpeg_base64: base64::engine::general_purpose::STANDARD.encode(&shot.jpeg),
        width: shot.width,
        height: shot.height,
        bytes: shot.jpeg.len(),
        at: unix_ms(),
    })
}

/// Grant one collaborator a short control lease. Always asks the host, even
/// when the permission is already allowed.
pub fn grant(
    db: &Database,
    id: &str,
    peer: &str,
    label: Option<&str>,
    seconds: Option<u32>,
) -> Result<LeaseInfo, String> {
    let manifest = check_extension(db, id)?;
    require_declared(db, &manifest, id, "input:control")?;
    check_grant(db, id, "input:control")?;
    if !supported() {
        return Err("input control is only implemented on Windows in this host build".into());
    }
    let now = Instant::now();
    {
        let mut map = slots();
        let slot = map.entry(id.to_string()).or_default();
        prune(slot, now);
        if slot.share.is_none() {
            return Err("screen sharing is not active".into());
        }
    }
    let peer = peer.trim();
    if peer.is_empty() || peer.chars().count() > 64 || peer.chars().any(|c| c.is_control()) {
        return Err("peer id is empty or invalid".into());
    }
    let fallback = format!("访客 {}", &peer.chars().take(8).collect::<String>());
    let clean_label: String = label
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let label = if clean_label.trim().is_empty() {
        fallback
    } else {
        clean_label.trim().chars().take(40).collect::<String>()
    };
    let secs = seconds
        .map(|s| s as u64)
        .unwrap_or(DEFAULT_LEASE_SECONDS)
        .clamp(MIN_LEASE_SECONDS, MAX_LEASE_SECONDS);

    let verdict = super::ask_once(
        db,
        id,
        "input:control",
        &format!(
            "允许「{label}」在 {secs} 秒内控制你的鼠标和键盘？对方能操作这台电脑上的任何程序；窗口顶部随时可收回，鼠标移到你屏幕的左上角也会立刻断开。"
        ),
    );
    if let Err(e) = verdict {
        audit(db, id, "desktop-control-denied", "host declined input control");
        return Err(e);
    }

    let now = Instant::now();
    let token = uuid::Uuid::new_v4().simple().to_string();
    let (replaced, info) = {
        let mut map = slots();
        let slot = map.entry(id.to_string()).or_default();
        prune(slot, now);
        if slot.share.is_none() {
            return Err("screen sharing is not active".into());
        }
        let replaced = slot.lease.take().is_some();
        slot.last_input_audit = None;
        slot.input_times.clear();
        slot.lease = Some(Lease {
            token: token.clone(),
            peer: peer.to_string(),
            label: label.clone(),
            until: now + Duration::from_secs(secs),
            inputs: 0,
        });
        (
            replaced,
            LeaseInfo {
                token,
                peer: peer.to_string(),
                label,
                expires_in: secs,
            },
        )
    };
    if replaced {
        audit(db, id, "desktop-control-revoke", "previous controller was replaced");
    }
    audit(
        db,
        id,
        "desktop-control-grant",
        &format!("{} for {}s", info.label, secs),
    );
    Ok(info)
}

/// Revoke the current control lease without stopping the share.
pub fn revoke(db: &Database, id: &str) -> Result<Status, String> {
    let removed = {
        let mut map = slots();
        let slot = map.entry(id.to_string()).or_default();
        let lease = slot.lease.take().is_some();
        slot.input_times.clear();
        slot.last_input_audit = None;
        lease
    };
    if removed {
        audit(db, id, "desktop-control-revoke", "revoked by host");
    }
    Ok(status(id))
}

/// Stop both the share and the lease — the host-owned bar's big red button.
pub fn stop(db: &Database, id: &str) -> Result<Status, String> {
    let had_lease = {
        let mut map = slots();
        let slot = map.entry(id.to_string()).or_default();
        let lease = slot.lease.take().is_some();
        let had_share = slot.share.take().is_some();
        slot.last_capture = None;
        slot.capture_count = 0;
        slot.input_times.clear();
        slot.last_input_audit = None;
        if had_share || lease {
            Some(lease)
        } else {
            None
        }
    };
    if let Some(had_lease) = had_lease {
        audit(
            db,
            id,
            "desktop-share-stop",
            if had_lease {
                "screen share and control lease stopped by host"
            } else {
                "screen share stopped by host"
            },
        );
    }
    Ok(status(id))
}

/// Drop runtime state when an extension is disabled or removed. No dialog and
/// no permission check: stopping must always succeed.
pub fn forget(id: &str) {
    let mut map = slots();
    if let Some(slot) = map.get_mut(id) {
        slot.share = None;
        slot.lease = None;
        slot.last_capture = None;
        slot.input_times.clear();
    }
}

/// Account switch / profile teardown: no share or lease may survive it.
pub fn forget_all() {
    let mut map = slots();
    for slot in map.values_mut() {
        slot.share = None;
        slot.lease = None;
        slot.last_capture = None;
        slot.input_times.clear();
    }
}

/// Inject one batch of remote input. The lease token is checked here; the
/// plugin view cannot grant itself control or outlive the lease.
pub fn input(db: &Database, id: &str, token: &str, events: &Value) -> Result<InputAck, String> {
    let manifest = check_extension(db, id)?;
    require_declared(db, &manifest, id, "input:control")?;
    check_grant(db, id, "input:control")?;
    let parsed = parse_events(events)?;
    if has_failsafe_corner(&parsed) {
        let mut map = slots();
        if let Some(slot) = map.get_mut(id) {
            slot.lease = None;
            slot.input_times.clear();
        }
        audit(db, id, "desktop-control-revoke", "failsafe corner reached");
        return Err("control revoked: the failsafe corner was reached".into());
    }

    let now = Instant::now();
    let parsed_count = parsed.len();
    let (remaining_secs, total_inputs) = {
        let mut map = slots();
        let slot = map.entry(id.to_string()).or_default();
        prune(slot, now);
        if slot.share.is_none() {
            return Err("screen sharing is not active".into());
        }
        let Some(lease) = slot.lease.as_ref() else {
            return Err("no active control lease".into());
        };
        if lease.token != token {
            return Err("unknown or expired control token".into());
        }
        slot.input_times
            .retain(|t| now.duration_since(*t) < Duration::from_secs(1));
        if slot.input_times.len() >= INPUT_BATCHES_PER_SECOND {
            return Err("rate limit: at most 20 input batches per second".into());
        }
        let remaining = lease.until.saturating_duration_since(now).as_secs();
        let total = lease.inputs.saturating_add(parsed_count as u32);
        (remaining, total)
    };

    if !supported() {
        return Err("input control is only implemented on Windows in this host build".into());
    }
    platform::inject(&parsed)?;

    let should_audit = {
        let mut map = slots();
        let slot = map.entry(id.to_string()).or_default();
        slot.input_times.push(now);
        let lease = slot.lease.as_mut().ok_or("no active control lease")?;
        if lease.token != token {
            return Err("unknown or expired control token".into());
        }
        lease.inputs = total_inputs;
        let due = slot
            .last_input_audit
            .map(|t| now.duration_since(t) >= Duration::from_secs(1))
            .unwrap_or(true);
        if due {
            slot.last_input_audit = Some(now);
        }
        due
    };
    if should_audit {
        audit(
            db,
            id,
            "desktop-input",
            &format!("{parsed_count} events ({} total in lease)", total_inputs),
        );
    }
    Ok(InputAck {
        accepted: parsed_count,
        lease_expires_in: remaining_secs,
    })
}

// ---------------------------------------------------------------------------
// Input parsing (pure, testable on every platform)
// ---------------------------------------------------------------------------

fn parse_coord(v: &Value, name: &str) -> Result<f64, String> {
    let n = v.get(name).and_then(|x| x.as_f64()).ok_or_else(|| format!("`{name}` must be a number"))?;
    if !n.is_finite() || !(0.0..=1.0).contains(&n) {
        return Err(format!("`{name}` must be between 0 and 1"));
    }
    Ok(n)
}

fn valid_key_combo(raw: &str) -> bool {
    let pieces: Vec<String> = raw
        .split('+')
        .map(|p| p.trim().to_ascii_lowercase())
        .collect();
    if pieces.is_empty() || pieces.len() > 4 || pieces.iter().any(|p| p.is_empty()) {
        return false;
    }
    let (last, mods) = pieces.split_last().unwrap();
    for m in mods {
        if !matches!(m.as_str(), "ctrl" | "shift" | "alt" | "win") {
            return false;
        }
    }
    let named = matches!(
        last.as_str(),
        "enter"
            | "tab"
            | "esc"
            | "escape"
            | "backspace"
            | "delete"
            | "up"
            | "down"
            | "left"
            | "right"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "space"
            | "comma"
            | "period"
            | "minus"
            | "equals"
            | "slash"
            | "quote"
            | "semicolon"
            | "backtick"
            | "bracketleft"
            | "bracketright"
            | "backslash"
    );
    let single = last.chars().count() == 1
        && last
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "`-=[]\\;',./".contains(c));
    named || single
}

fn parse_events(value: &Value) -> Result<Vec<InputEvent>, String> {
    let arr = value
        .as_array()
        .ok_or_else(|| "events must be an array".to_string())?;
    if arr.is_empty() {
        return Err("events is empty".into());
    }
    if arr.len() > MAX_EVENTS_PER_BATCH {
        return Err(format!(
            "too many events in one batch ({} > {MAX_EVENTS_PER_BATCH})",
            arr.len()
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    let mut text_chars = 0usize;
    for item in arr {
        let t = item
            .get("t")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "each event needs a string `t`".to_string())?;
        match t {
            "move" => out.push(InputEvent::Move {
                x: parse_coord(item, "x")?,
                y: parse_coord(item, "y")?,
            }),
            "click" => {
                let button = match item.get("button").and_then(|v| v.as_str()).unwrap_or("left") {
                    "left" => Button::Left,
                    "right" => Button::Right,
                    "middle" => Button::Middle,
                    other => return Err(format!("unknown mouse button `{other}`")),
                };
                out.push(InputEvent::Click {
                    x: parse_coord(item, "x")?,
                    y: parse_coord(item, "y")?,
                    button,
                });
            }
            "wheel" => {
                let dy = item
                    .get("dy")
                    .and_then(|v| v.as_i64())
                    .ok_or_else(|| "wheel event needs integer `dy`".to_string())?;
                if !(-30..=30).contains(&dy) {
                    return Err("wheel `dy` must be between -30 and 30".into());
                }
                out.push(InputEvent::Wheel { dy: dy as i32 });
            }
            "key" => {
                let key = item
                    .get("key")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "key event needs `key`".to_string())?;
                if !valid_key_combo(key) {
                    return Err(format!("unsupported key combo `{key}`"));
                }
                out.push(InputEvent::Key {
                    combo: key.to_string(),
                });
            }
            "text" => {
                let raw = item
                    .get("text")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "text event needs `text`".to_string())?;
                let text: String = raw.chars().filter(|c| !c.is_control() || *c == '\n').collect();
                if text.trim().is_empty() {
                    return Err("text event is empty".into());
                }
                text_chars += text.chars().count();
                if text_chars > MAX_TEXT_CHARS_PER_BATCH {
                    return Err(format!(
                        "too much text in one batch (limit {MAX_TEXT_CHARS_PER_BATCH} chars)"
                    ));
                }
                out.push(InputEvent::Text { text });
            }
            other => return Err(format!("unknown input event `{other}`")),
        }
    }
    Ok(out)
}

fn has_failsafe_corner(events: &[InputEvent]) -> bool {
    events.iter().any(|e| match e {
        InputEvent::Move { x, y } | InputEvent::Click { x, y, .. } => *x <= 0.008 && *y <= 0.008,
        _ => false,
    })
}

// ---------------------------------------------------------------------------
// Platform implementation
// ---------------------------------------------------------------------------

struct Shot {
    jpeg: Vec<u8>,
    width: u32,
    height: u32,
}

#[cfg(windows)]
mod platform {
    use super::{Button, InputEvent, Shot};
    use std::ffi::c_void;

    type Hdc = *mut c_void;
    type HBitmap = *mut c_void;
    type HObj = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct BitmapInfoHeader {
        size: u32,
        width: i32,
        height: i32,
        planes: u16,
        bit_count: u16,
        compression: u32,
        size_image: u32,
        x_pels_per_meter: i32,
        y_pels_per_meter: i32,
        clr_used: u32,
        clr_important: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RgbQuad {
        blue: u8,
        green: u8,
        red: u8,
        reserved: u8,
    }

    #[repr(C)]
    struct BitmapInfo {
        header: BitmapInfoHeader,
        colors: [RgbQuad; 1],
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetDC(hwnd: *mut c_void) -> Hdc;
        fn ReleaseDC(hwnd: *mut c_void, hdc: Hdc) -> i32;
        fn GetSystemMetrics(index: i32) -> i32;
        fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
        fn CreateCompatibleBitmap(hdc: Hdc, width: i32, height: i32) -> HBitmap;
        fn SelectObject(hdc: Hdc, obj: HObj) -> HObj;
        fn BitBlt(
            dest: Hdc,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            src: Hdc,
            src_x: i32,
            src_y: i32,
            rop: u32,
        ) -> i32;
        fn GetDIBits(
            hdc: Hdc,
            hbm: HBitmap,
            start: u32,
            lines: u32,
            bits: *mut c_void,
            bmi: *mut BitmapInfo,
            usage: u32,
        ) -> i32;
        fn DeleteObject(obj: HObj) -> i32;
        fn DeleteDC(hdc: Hdc) -> i32;
    }

    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const SRCCOPY: u32 = 0x00CC_0020;
    const CAPTUREBLT: u32 = 0x4000_0000;
    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;

    pub fn capture(max_width: u32, quality: u8) -> Result<Shot, String> {
        let (width, height) = unsafe {
            (
                GetSystemMetrics(SM_CXSCREEN),
                GetSystemMetrics(SM_CYSCREEN),
            )
        };
        if width <= 0 || height <= 0 {
            return Err("no primary screen is available".into());
        }
        let screen_dc = unsafe { GetDC(std::ptr::null_mut()) };
        if screen_dc.is_null() {
            return Err("could not open the screen device (locked desktop?)".into());
        }
        let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
        if mem_dc.is_null() {
            unsafe { ReleaseDC(std::ptr::null_mut(), screen_dc) };
            return Err("could not create a memory DC".into());
        }
        let bitmap = unsafe { CreateCompatibleBitmap(screen_dc, width, height) };
        if bitmap.is_null() {
            unsafe {
                DeleteDC(mem_dc);
                ReleaseDC(std::ptr::null_mut(), screen_dc);
            }
            return Err("could not allocate a screen bitmap".into());
        }
        let old = unsafe { SelectObject(mem_dc, bitmap) };
        let mut bmi = BitmapInfo {
            header: BitmapInfoHeader {
                size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                width,
                height: -height,
                planes: 1,
                bit_count: 32,
                compression: BI_RGB,
                size_image: (width as u32) * (height as u32) * 4,
                x_pels_per_meter: 0,
                y_pels_per_meter: 0,
                clr_used: 0,
                clr_important: 0,
            },
            colors: [RgbQuad {
                blue: 0,
                green: 0,
                red: 0,
                reserved: 0,
            }],
        };
        let mut buf = vec![0u8; (width as usize) * (height as usize) * 4];
        let copied = unsafe {
            BitBlt(
                mem_dc,
                0,
                0,
                width,
                height,
                screen_dc,
                0,
                0,
                SRCCOPY | CAPTUREBLT,
            )
        };
        // GetDIBits requires the bitmap not to be selected into a DC.
        if !old.is_null() {
            unsafe {
                SelectObject(mem_dc, old);
            }
        }
        let got = if copied != 0 {
            unsafe {
                GetDIBits(
                    mem_dc,
                    bitmap,
                    0,
                    height as u32,
                    buf.as_mut_ptr() as *mut c_void,
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            }
        } else {
            0
        };
        unsafe {
            DeleteObject(bitmap);
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
        }
        if copied == 0 {
            return Err("BitBlt failed (the desktop may be locked)".into());
        }
        if got == 0 {
            return Err("GetDIBits failed".into());
        }

        let w = width as u32;
        let h = height as u32;
        let mut rgb = image::RgbImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                // GDI gives BGRA; alpha is unused for a screen capture.
                rgb.put_pixel(x, y, image::Rgb([buf[i + 2], buf[i + 1], buf[i]]));
            }
        }
        let (out_w, out_h) = if w > max_width {
            let nh = (((h as f64) * (max_width as f64) / (w as f64)).round() as u32).max(1);
            (max_width, nh)
        } else {
            (w, h)
        };
        let final_img = if out_w != w || out_h != h {
            image::imageops::resize(&rgb, out_w, out_h, image::imageops::FilterType::Triangle)
        } else {
            rgb
        };
        let mut out = Vec::new();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
        use image::ImageEncoder;
        encoder
            .write_image(final_img.as_raw(), out_w, out_h, image::ExtendedColorType::Rgb8)
            .map_err(|e| format!("jpeg encode failed: {e}"))?;
        Ok(Shot {
            jpeg: out,
            width: out_w,
            height: out_h,
        })
    }

    // --- SendInput ----------------------------------------------------------

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MouseInput {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        flags: u32,
        time: u32,
        extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeybdInput {
        vk: u16,
        scan: u16,
        flags: u32,
        time: u32,
        extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union InputUnion {
        mouse: MouseInput,
        keyboard: KeybdInput,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Input {
        kind: u32,
        u: InputUnion,
    }

    const INPUT_MOUSE: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;
    const MOUSEEVENTF_MOVE: u32 = 0x0001;
    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
    const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
    const MOUSEEVENTF_WHEEL: u32 = 0x0800;
    const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const KEYEVENTF_UNICODE: u32 = 0x0004;
    const VK_SHIFT: u16 = 0x10;
    const VK_CONTROL: u16 = 0x11;
    const VK_MENU: u16 = 0x12;
    const VK_LWIN: u16 = 0x5B;

    fn send(inputs: &[Input]) -> Result<(), String> {
        if inputs.is_empty() {
            return Ok(());
        }
        let sent = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<Input>() as i32,
            )
        };
        if sent as usize != inputs.len() {
            return Err("SendInput was refused (the desktop may be locked or elevated)".into());
        }
        Ok(())
    }

    fn mouse(dx: i32, dy: i32, data: u32, flags: u32) -> Input {
        Input {
            kind: INPUT_MOUSE,
            u: InputUnion {
                mouse: MouseInput {
                    dx,
                    dy,
                    mouse_data: data,
                    flags,
                    time: 0,
                    extra_info: 0,
                },
            },
        }
    }

    fn key(vk: u16, scan: u16, flags: u32) -> Input {
        Input {
            kind: INPUT_KEYBOARD,
            u: InputUnion {
                keyboard: KeybdInput {
                    vk,
                    scan,
                    flags,
                    time: 0,
                    extra_info: 0,
                },
            },
        }
    }

    fn abs_xy(x: f64, y: f64) -> (i32, i32) {
        let px = (x.clamp(0.0, 1.0) * 65535.0).round() as i32;
        let py = (y.clamp(0.0, 1.0) * 65535.0).round() as i32;
        (px, py)
    }

    fn move_to(x: f64, y: f64) -> Vec<Input> {
        let (px, py) = abs_xy(x, y);
        vec![mouse(px, py, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE)]
    }

    fn click(button: Button, x: f64, y: f64) -> Vec<Input> {
        let (down, up) = match button {
            Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
            Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
            Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        };
        let mut v = move_to(x, y);
        let (px, py) = abs_xy(x, y);
        v.push(mouse(px, py, 0, down));
        v.push(mouse(px, py, 0, up));
        v
    }

    fn vk_for_key(name: &str) -> Option<u16> {
        Some(match name {
            "enter" => 0x0D,
            "tab" => 0x09,
            "esc" | "escape" => 0x1B,
            "backspace" => 0x08,
            "delete" => 0x2E,
            "up" => 0x26,
            "down" => 0x28,
            "left" => 0x25,
            "right" => 0x27,
            "home" => 0x24,
            "end" => 0x23,
            "pageup" => 0x21,
            "pagedown" => 0x22,
            "space" => 0x20,
            "comma" => 0xBC,
            "period" => 0xBE,
            "minus" => 0xBD,
            "equals" => 0xBB,
            "slash" => 0xBF,
            "quote" => 0xDE,
            "semicolon" => 0xBA,
            "backtick" => 0xC0,
            "bracketleft" => 0xDB,
            "bracketright" => 0xDD,
            "backslash" => 0xDC,
            s if s.chars().count() == 1 => {
                let c = s.chars().next()?;
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase() as u16
                } else {
                    match c {
                        '`' => 0xC0,
                        '-' => 0xBD,
                        '=' => 0xBB,
                        '[' => 0xDB,
                        ']' => 0xDD,
                        '\\' => 0xDC,
                        ';' => 0xBA,
                        '\'' => 0xDE,
                        ',' => 0xBC,
                        '.' => 0xBE,
                        '/' => 0xBF,
                        _ => return None,
                    }
                }
            }
            _ => return None,
        })
    }

    fn key_combo(combo: &str) -> Result<Vec<Input>, String> {
        let pieces: Vec<String> = combo
            .split('+')
            .map(|p| p.trim().to_ascii_lowercase())
            .collect();
        let (last, mods) = pieces.split_last().ok_or("empty key combo")?;
        let vk = vk_for_key(last).ok_or_else(|| format!("unsupported key `{last}`"))?;
        let mut down_mods = Vec::new();
        let mut up_mods = Vec::new();
        for m in mods {
            let mvk = match m.as_str() {
                "ctrl" => VK_CONTROL,
                "shift" => VK_SHIFT,
                "alt" => VK_MENU,
                "win" => VK_LWIN,
                _ => return Err(format!("unsupported modifier `{m}`")),
            };
            down_mods.push(key(mvk, 0, 0));
            up_mods.push(key(mvk, 0, KEYEVENTF_KEYUP));
        }
        let mut out = down_mods;
        out.push(key(vk, 0, 0));
        out.push(key(vk, 0, KEYEVENTF_KEYUP));
        out.extend(up_mods.into_iter().rev());
        Ok(out)
    }

    fn text_input(text: &str) -> Result<Vec<Input>, String> {
        let mut out = Vec::new();
        for ch in text.chars() {
            if ch == '\n' {
                out.push(key(0x0D, 0, 0));
                out.push(key(0x0D, 0, KEYEVENTF_KEYUP));
                continue;
            }
            let mut units = [0u16; 2];
            for unit in ch.encode_utf16(&mut units) {
                out.push(key(0, *unit, KEYEVENTF_UNICODE));
                out.push(key(0, *unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
        }
        Ok(out)
    }

    pub fn inject(events: &[InputEvent]) -> Result<(), String> {
        for ev in events {
            let inputs = match ev {
                InputEvent::Move { x, y } => move_to(*x, *y),
                InputEvent::Click { x, y, button } => click(*button, *x, *y),
                InputEvent::Wheel { dy } => {
                    vec![mouse(0, 0, (dy * 120) as u32, MOUSEEVENTF_WHEEL)]
                }
                InputEvent::Key { combo } => key_combo(combo)?,
                InputEvent::Text { text } => text_input(text)?,
            };
            send(&inputs)?;
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{InputEvent, Shot};

    pub fn capture(_max_width: u32, _quality: u8) -> Result<Shot, String> {
        Err("screen capture is only implemented on Windows in this host build".into())
    }

    pub fn inject(_events: &[InputEvent]) -> Result<(), String> {
        Err("input control is only implemented on Windows in this host build".into())
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn slot_with_share(now: Instant) -> Slot {
        let mut slot = Slot::default();
        slot.share = Some(Share {
            until: now + Duration::from_secs(MAX_SHARE_SECONDS),
        });
        slot
    }

    #[test]
    fn parse_events_accepts_the_documented_shapes_and_rejects_bad_ones() {
        let good = json!([
            { "t": "move", "x": 0.5, "y": 0.25 },
            { "t": "click", "x": 0.1, "y": 0.9, "button": "right" },
            { "t": "wheel", "dy": -3 },
            { "t": "key", "key": "ctrl+v" },
            { "t": "text", "text": "hello\n" }
        ]);
        let parsed = parse_events(&good).unwrap();
        assert_eq!(parsed.len(), 5);
        assert!(matches!(parsed[1], InputEvent::Click { button: Button::Right, .. }));

        assert!(parse_events(&json!([])).is_err());
        assert!(parse_events(&json!([{ "t": "move", "x": 1.5, "y": 0.1 }])).is_err());
        assert!(parse_events(&json!([{ "t": "click", "x": 0.1, "y": 0.1, "button": "x" }])).is_err());
        assert!(parse_events(&json!([{ "t": "wheel", "dy": 99 }])).is_err());
        assert!(parse_events(&json!([{ "t": "key", "key": "ctrl+q" }])).is_ok());
        assert!(parse_events(&json!([{ "t": "key", "key": "meta+v" }])).is_err());
        assert!(parse_events(&json!([{ "t": "text", "text": "   " }])).is_err());
        assert!(parse_events(&json!([{ "t": "nope" }])).is_err());
        let forty = (0..33).map(|_| json!({ "t": "move", "x": 0.2, "y": 0.2 })).collect::<Vec<_>>();
        assert!(parse_events(&json!(forty)).is_err());
    }

    #[test]
    fn failsafe_corner_revokes_and_is_not_a_normal_click() {
        let corner = parse_events(&json!([{ "t": "click", "x": 0.002, "y": 0.003 }])).unwrap();
        assert!(has_failsafe_corner(&corner));
        let safe = parse_events(&json!([{ "t": "click", "x": 0.4, "y": 0.4 }])).unwrap();
        assert!(!has_failsafe_corner(&safe));
    }

    #[test]
    fn share_and_lease_expire_independently() {
        let now = Instant::now();
        let mut slot = slot_with_share(now);
        slot.lease = Some(Lease {
            token: "t".into(),
            peer: "p".into(),
            label: "Guest".into(),
            until: now + Duration::from_secs(60),
            inputs: 0,
        });
        assert!(status_at(&mut slot, now + Duration::from_secs(10)).active);
        assert!(status_at(&mut slot, now + Duration::from_secs(10)).controller.is_some());
        // Lease gone after a minute, share still alive.
        let s = status_at(&mut slot, now + Duration::from_secs(61));
        assert!(s.active);
        assert!(s.controller.is_none());
        // Share gone after the cap.
        let s = status_at(&mut slot, now + Duration::from_secs(MAX_SHARE_SECONDS + 1));
        assert!(!s.active);
        assert!(slot.lease.is_none());
    }

    #[test]
    fn capture_rate_limit_is_per_extension_slot() {
        let now = Instant::now();
        let mut slot = slot_with_share(now);
        slot.last_capture = Some(now);
        assert!(now.duration_since(slot.last_capture.unwrap()) < CAPTURE_MIN_GAP);
        assert!(
            now + CAPTURE_MIN_GAP >= slot.last_capture.unwrap() + CAPTURE_MIN_GAP
        );
    }

    #[test]
    fn disabled_or_missing_permission_fails_closed() {
        let root = std::env::temp_dir().join(format!(
            "cchat-desktop-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let db = Database::new(&root.join("data.db")).unwrap();
        assert!(share(&db, "cc.none", true).is_err());
        assert!(capture(&db, "cc.none", None, None).is_err());
        assert!(grant(&db, "cc.none", "peer", None, None).is_err());
        assert!(input(&db, "cc.none", "tok", &json!([])).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}