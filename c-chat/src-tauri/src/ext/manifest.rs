//! v2 extension manifest — ONE file per extension.
//!
//! Design rules this file enforces (card 2):
//!
//!   * **One manifest.** No `plugin.json` + `extension.json` pair, no
//!     "capability bundle" indirection: `manifest.json` at the package root
//!     describes everything the extension is.
//!   * **Views, not windows.** A view declares one of three containers
//!     (`sidebar` | `tab` | `canvas`). `window` is rejected *by name* with a
//!     reason, because taking over the whole window is what the old
//!     `ui:override` did and what this platform deliberately does not offer.
//!   * **No state machine.** Nothing here can request "enter mode"; an
//!     extension is either enabled (its views show up in their containers) or
//!     it is not.
//!   * **Fail closed.** Unknown fields, unknown permissions, unsafe paths and
//!     bad ids are errors, not warnings.

use serde::{de, Deserialize, Deserializer, Serialize};
use std::path::Path;

/// File name at the top of every extension folder.
pub const MANIFEST_FILE: &str = "manifest.json";
/// The only manifest schema version this host understands.
pub const MANIFEST_VERSION: u32 = 2;
/// Hard cap on views per extension — a package is not an app suite.
const MAX_VIEWS: usize = 8;
/// Hard cap on declared slash commands per extension.
const MAX_COMMANDS: usize = 8;
/// A command's label is printed inline in the settings card and in the
/// composer menu, so it gets a length budget like a button would.
pub const MAX_COMMAND_TITLE: usize = 40;
/// Same for the one-line explanation under it.
pub const MAX_COMMAND_DESC: usize = 200;

// ---------------------------------------------------------------------------
// Events (card 4)
// ---------------------------------------------------------------------------

/// A message arrived (inbound or local echo) and was stored.
pub const EVENT_MESSAGE_NEW: &str = "message:new";

/// Every event an extension may subscribe to. Deliberately short: an event is
/// a promise the host keeps, so it is added when the payload is stable.
pub const KNOWN_EVENTS: &[&str] = &[EVENT_MESSAGE_NEW];

/// The permission an event's payload requires. Subscribing without declaring
/// the permission is a manifest error — you cannot read messages you never
/// asked to read.
pub fn permission_for_event(event: &str) -> Option<&'static str> {
    match event {
        EVENT_MESSAGE_NEW => Some("read:messages"),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Where a view may live. The host renders the container chrome; the
/// extension only fills the content area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    /// A panel in the left/right sidebar rail.
    Sidebar,
    /// A page in the workspace tab strip.
    Tab,
    /// A surface inside a conversation (per-chat canvas).
    Canvas,
}

impl Container {
    pub fn as_str(self) -> &'static str {
        match self {
            Container::Sidebar => "sidebar",
            Container::Tab => "tab",
            Container::Canvas => "canvas",
        }
    }
}

/// Hand-written so that `window` gets a *reason*, not serde's generic
/// "unknown variant" message. Anyone migrating an old `ui:override` package
/// reads why this is gone the moment they try it.
impl<'de> Deserialize<'de> for Container {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        match raw.as_str() {
            "sidebar" => Ok(Container::Sidebar),
            "tab" => Ok(Container::Tab),
            "canvas" => Ok(Container::Canvas),
            "window" => Err(de::Error::custom(
                "container `window` is not supported: an extension may add a view, it may never take over the window (no takeover, no enter/exit mode)",
            )),
            other => Err(de::Error::custom(format!(
                "unknown container `{other}` (allowed: sidebar, tab, canvas)"
            ))),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostReq {
    /// Minimum host semver this extension claims to work with. Empty = any.
    #[serde(default)]
    pub min_version: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewDecl {
    pub id: String,
    pub title: String,
    pub container: Container,
    /// Entry document, relative to the extension folder (`panel.html`).
    pub entry: String,
    #[serde(default)]
    pub description: String,
}

/// One slash command an extension contributes to the composer.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommandDecl {
    /// Bare name after the `/` (e.g. `echo`).
    pub id: String,
    /// Composer label.
    pub title: String,
    #[serde(default)]
    pub description: String,
}

/// What the registry prints for a command (card 15). Validation refuses an
/// empty title, so the fallback is only a belt-and-braces guard against a row
/// with no text at all — a command you cannot see is a command you cannot use.
impl CommandDecl {
    pub fn label(&self) -> &str {
        if self.title.trim().is_empty() {
            &self.id
        } else {
            &self.title
        }
    }
}

/// Optional logic half of an extension: a wasm module that answers events and
/// commands. Absent = a pure view extension (HTML only).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LogicDecl {
    /// Module path relative to the extension folder (`main.wasm`).
    pub entry: String,
    /// Events to deliver; each must be in [`KNOWN_EVENTS`].
    #[serde(default)]
    pub events: Vec<String>,
    /// Commands to offer in the composer.
    #[serde(default)]
    pub commands: Vec<CommandDecl>,
}

/// One room, as declared by the package (card 14).
///
/// Two spellings are accepted, because the first one is what every existing
/// package already wrote:
///
///   "lobby"                                  — just a name
///   { "id": "lobby", "title": "大厅", "max": 8 }
///
/// The extra fields are not decoration: `title` is what the host shows in the
/// room list, and `max` is the seat count the host will enforce. A bare name
/// still works and gets a generated label — a registry that breaks old
/// packages would not be a registry.
#[derive(Debug, Clone, Serialize)]
pub struct RoomDecl {
    pub id: String,
    /// Display name. Empty = the host shows the id.
    #[serde(default)]
    pub title: String,
    /// Seats. 0 = the host's default; otherwise 2–32.
    #[serde(default)]
    pub max: u16,
}

/// What the registry shows for a room: never the raw manifest blob.
impl RoomDecl {
    pub fn label(&self) -> &str {
        if self.title.trim().is_empty() {
            &self.id
        } else {
            &self.title
        }
    }

    pub fn seats(&self) -> u16 {
        if self.max == 0 {
            DEFAULT_ROOM_SEATS
        } else {
            self.max
        }
    }
}

/// Seats when the manifest does not say: small on purpose. A room is a table,
/// not a broadcast channel.
pub const DEFAULT_ROOM_SEATS: u16 = 8;
/// A room larger than this is a server, and this host is not one.
pub const MAX_ROOM_SEATS: u16 = 32;

impl<'de> Deserialize<'de> for RoomDecl {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        /// The object spelling, before validation.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Full {
            id: String,
            #[serde(default)]
            title: String,
            #[serde(default)]
            max: u16,
        }

        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Either {
            Name(String),
            Full(Full),
        }

        Ok(match Either::deserialize(d)? {
            Either::Name(id) => RoomDecl { id, title: String::new(), max: 0 },
            Either::Full(f) => RoomDecl { id: f.id, title: f.title, max: f.max },
        })
    }
}

/// The realtime band (card 8): rooms this extension may open.
///
/// A room is a name, not a resource: what it means is the extension's business.
/// The host's business is that a room was *declared*, that the door
/// (`access:network`) was opened by the user, and that frames never become
/// messages. Absent `realtime` = this package cannot open a room at all.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RealtimeDecl {
    #[serde(default)]
    pub rooms: Vec<RoomDecl>,
}

/// Hard cap on rooms per extension: a lobby, not a server fleet.
const MAX_ROOMS: usize = 4;

/// Longest accepted `license` value. This field is a label, not a document.
pub const MAX_LICENSE_LEN: usize = 64;

/// The file that actually carries the grant. Named once, checked everywhere.
pub const LICENSE_FILE: &str = "LICENSE";
/// The package's own instructions, surfaced in the settings card.
pub const README_FILE: &str = "README.md";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub manifest_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    /// SPDX identifier or a short free-form name (`MIT`, `Apache-2.0`). The
    /// package's `LICENSE` file is what actually grants the rights; this field
    /// is the one-line answer the settings card can print without opening it.
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub host: HostReq,
    #[serde(default)]
    pub views: Vec<ViewDecl>,
    #[serde(default)]
    pub permissions: Vec<String>,
    /// Optional wasm logic (card 4). A view-only package omits it entirely.
    #[serde(default)]
    pub logic: Option<LogicDecl>,
    /// Optional realtime rooms (card 8). Absent = no live channel at all.
    #[serde(default)]
    pub realtime: Option<RealtimeDecl>,
    /// Browser features this page relies on that this host does not hand out
    /// for free (card 12). Absent = the page gets exactly what a browser gives
    /// an opaque-origin frame: nothing.
    #[serde(default)]
    pub compat: Vec<String>,
    /// Optional single theme pack (card 16). Kept for compatibility; a
    /// package offering several presets uses `themes` instead.
    #[serde(default)]
    pub theme: Option<ThemeDecl>,
    /// Optional theme gallery (card 16 v2): several presets from one package,
    /// indexed as a list so a theme plugin can package more than one look.
    #[serde(default)]
    pub themes: Vec<ThemeDecl>,
    /// Optional outbound HTTP scope (card 18). Absent = this package cannot
    /// reach the network at all; present = exactly these hosts and no others.
    #[serde(default)]
    pub http: Option<HttpDecl>,
    /// Optional UI contribution points (卡 G). Absent = the package's views
    /// stay in their own containers and appear nowhere else.
    #[serde(default)]
    pub contributions: Vec<ContributionDecl>,
    /// Optional host-preference suggestions (卡 F 修正). A package that only
    /// works while the host stays resident may say so — it may not say what the
    /// setting *is*. Absent = it asks for nothing.
    #[serde(default)]
    pub recommendations: Vec<RecommendationDecl>,
    /// 卡 J：谁才能调用这个包的工具。v1 只认 `cc.agent`（宿主内置助手）。
    #[serde(default)]
    pub requires: Vec<String>,
    /// 卡 J：这个包愿意被助手调用的工具。声明本身不授予任何能力——勾选才是。
    #[serde(default)]
    pub tools: Vec<ToolDecl>,
}

// ---------------------------------------------------------------------------
// UI contributions (卡 G)
// ---------------------------------------------------------------------------
//
// A contribution is one sentence: "this view of mine also belongs *there*".
// The host owns the chrome — the chip in a conversation header, the block in
// settings — and the package only says which of its views fills it.
//
// No new permission is introduced. Every slot is gated by a door that already
// exists, because a contribution is host chrome, and host chrome is what
// `ui:sidebar` / `ui:canvas` already mean:
//
//   chat.header      → ui:canvas   (a surface tied to one conversation)
//   settings.section → ui:sidebar  (a panel the user opens beside the window)
//
// A slot list that could grow without a door behind it would be a second
// permission system wearing a friendlier name.

pub const SLOT_CHAT_HEADER: &str = "chat.header";
pub const SLOT_SETTINGS_SECTION: &str = "settings.section";
pub const KNOWN_SLOTS: &[&str] = &[SLOT_CHAT_HEADER, SLOT_SETTINGS_SECTION];

/// Hard cap: a header with nine chips is a toolbar, and this host is not one.
const MAX_CONTRIBUTIONS: usize = 6;

/// Which existing door makes a slot something the user can see.
pub fn slot_permission(slot: &str) -> Option<&'static str> {
    match slot {
        SLOT_CHAT_HEADER => Some("ui:canvas"),
        SLOT_SETTINGS_SECTION => Some("ui:sidebar"),
        _ => None,
    }
}

/// `{ "slot": "chat.header", "view": "main", "title": "笔记" }`
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContributionDecl {
    pub slot: String,
    /// View id this entry opens. Must be declared in `views`.
    pub view: String,
    /// Label on the entry. Empty = the view's own title.
    #[serde(default)]
    pub title: String,
}

// ---------------------------------------------------------------------------
// Recommendations (卡 F 修正)
// ---------------------------------------------------------------------------
//
// A recommendation is *advice about a host preference*, never a requirement and
// never a write. The host prints it beside the switch and then forgets it: no
// dialog, no install-time change, no default flipped on the user's behalf.
//
// Only keys this host actually knows are surfaced. An unknown key is not a
// typo to reject at install — it may be a package written for a later host, and
// failing the install over a *suggestion* would be absurd.

/// The one preference a package may currently have an opinion about.
pub const REC_CLOSE_TO_TRAY: &str = "close_to_tray";
pub const KNOWN_RECOMMENDATIONS: &[&str] = &[REC_CLOSE_TO_TRAY];

/// A reason prints inside one line of the settings card, next to a switch.
pub const MAX_REASON_LEN: usize = 60;

/// `{ "key": "close_to_tray", "reason": "定时任务要靠进程活着才能跑" }`
///
/// No `deny_unknown_fields`: a future attribute on a suggestion must not turn
/// an installable package into a broken one.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RecommendationDecl {
    pub key: String,
    #[serde(default)]
    pub reason: String,
}

/// A package with an opinion about eight preferences is lobbying, not helping.
const MAX_RECOMMENDATIONS: usize = 4;

/// Trim a reason to the one line the card can hold, cutting on a char boundary.
pub fn clamp_reason(raw: &str) -> String {
    let text = raw.trim();
    if text.chars().count() <= MAX_REASON_LEN {
        return text.to_string();
    }
    let kept: String = text.chars().take(MAX_REASON_LEN - 1).collect();
    format!("{kept}…")
}

// ---------------------------------------------------------------------------
// Agent tools (卡 J)
// ---------------------------------------------------------------------------
//
// A tool is **not** a permission. Declaring one grants nothing: it is a sentence
// to the user — "this package could call this URL, if you tick this row". The
// user ticks; the model is offered the tool; the host still applies the
// package's own `http` door and its own allowlist to every single call. So the
// whole new surface here is one checkbox list, and unticking it takes the
// capability away immediately.
//
// `requires` is the other half: a tool exists to be called by an agent, so a
// tool-bearing package has to say which agent it is talking to. v1 knows
// exactly one answer (`cc.agent`, the host's built-in assistant) — a
// prerequisite a package cannot invent, because it is a claim about *this* host.

/// The one prerequisite this host can satisfy.
pub const PREREQ_AGENT: &str = "cc.agent";
/// Prerequisites a manifest may name. Anything else is a typo or a wish.
pub const KNOWN_REQUIRES: &[&str] = &[PREREQ_AGENT];

/// The only tool kind v1 can run. An unknown kind still installs and still
/// shows up in the panel — it fails honestly at the moment of the call
/// (`unsupported_kind`), because a package written for a later host must not
/// become uninstallable on this one.
pub const KIND_HTTP: &str = "http";

/// Names the host itself answers. A package may not shadow them: the model
/// would then be choosing between two `send_message`s with different meanings.
pub const RESERVED_TOOL_NAMES: &[&str] = &["send_message"];

/// Hard cap. Eight rows is a panel; eighty is a product nobody reads.
pub const MAX_TOOLS: usize = 8;
/// The description is the *entire* basis on which the model picks a tool, so it
/// gets a real sentence — and a ceiling, because it is printed in the panel too.
pub const MAX_TOOL_DESC: usize = 200;

/// `{ "name": "weather", "description": "...", "kind": "http",
///   "args": { "url": "https://api.example.com/weather", "method": "GET" } }`
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDecl {
    pub name: String,
    pub description: String,
    pub kind: String,
    /// Kind-specific template. For `http`: `url` (mandatory) and `method`
    /// (`GET` | `POST`, default `GET`).
    #[serde(default)]
    pub args: Option<serde_json::Value>,
}

/// `^[a-z][a-z0-9_]{1,31}$`. Lowercase only: two packages differing by case is
/// a bug the model would inherit, and every function-calling API has to be able
/// to spell the name.
pub fn valid_tool_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    let rest = chars.as_str();
    (2..=32).contains(&name.chars().count())
        && rest
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The URL a `kind: "http"` tool would call, already checked against this
/// package's own allowlist. Shared by install-time validation and the runtime,
/// so the two can never disagree about where a call goes.
pub fn http_target(decl: &ToolDecl, http: Option<&HttpDecl>) -> Result<(String, String, u16, String), String> {
    let args = decl
        .args
        .as_ref()
        .ok_or_else(|| format!("tool `{}` is kind `http` but declares no `args`", decl.name))?;
    let url = args
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("tool `{}` needs `args.url`", decl.name))?;
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("tool `{}` url: {e}", decl.name))?;
    let scheme = parsed.scheme().to_string();
    if scheme != "http" && scheme != "https" {
        return Err(format!(
            "tool `{}` url scheme `{scheme}` is not allowed (http/https only)",
            decl.name
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| format!("tool `{}` url has no host", decl.name))?
        .to_ascii_lowercase();
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| format!("tool `{}` url has no port", decl.name))?;
    let allowed = http
        .map(|h| {
            h.hosts
                .iter()
                .filter_map(|raw| parse_host_entry(raw).ok())
                .any(|rule| rule.covers(&scheme, &host, port))
        })
        .unwrap_or(false);
    if !allowed {
        return Err(format!(
            "tool `{}` calls `{host}`, which is not in this package's `http.hosts` — add it there first",
            decl.name
        ));
    }
    Ok((scheme, host, port, url.to_string()))
}

/// The method a `kind: "http"` tool uses. Default `GET`; anything else is
/// refused at install, because "call DELETE on demand" is not a tool.
pub fn tool_method(decl: &ToolDecl) -> Result<String, String> {
    let method = decl
        .args
        .as_ref()
        .and_then(|a| a.get("method"))
        .and_then(|v| v.as_str())
        .unwrap_or("GET")
        .trim()
        .to_ascii_uppercase();
    if method != "GET" && method != "POST" {
        return Err(format!(
            "tool `{}` method `{method}` is not one the host runs (GET or POST)",
            decl.name
        ));
    }
    Ok(method)
}

// ---------------------------------------------------------------------------
// Outbound HTTP (card 18)
// ---------------------------------------------------------------------------

/// Hard cap on allowlisted hosts: the settings card prints every one of them,
/// and an allowlist nobody can read is not a promise the user can check.
pub const MAX_HTTP_HOSTS: usize = 8;
/// Longest accepted host entry (a DNS name's own ceiling).
pub const MAX_HTTP_HOST_LEN: usize = 253;

/// `"http": { "hosts": ["api.example.com", "https://hooks.example.com"] }`
///
/// The list is the whole declaration. There is no `*` catch-all, no regex, no
/// "allow everything for this one call", and no header or method whitelist to
/// negotiate: the host proxy has one policy and applies it to every package.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpDecl {
    pub hosts: Vec<String>,
}

/// One parsed allowlist entry. `scheme` is `Some` only when the author pinned
/// one; `wildcard` means "any subdomain of `host`", never the bare domain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostRule {
    pub scheme: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    pub wildcard: bool,
}

impl HostRule {
    /// Normalised spelling for display and storage: `https://api.example.com:8443`.
    pub fn render(&self) -> String {
        let mut out = String::new();
        if let Some(s) = &self.scheme {
            out.push_str(s);
            out.push_str("://");
        }
        if self.wildcard {
            out.push_str("*.");
        }
        out.push_str(&self.host);
        if let Some(p) = self.port {
            out.push(':');
            out.push_str(&p.to_string());
        }
        out
    }
}

/// Parse one allowlist entry, or say exactly why it is not one.
///
/// Deliberately strict, because this string becomes a network permission:
///   * `http://` / `https://` may pin the scheme; any other scheme is refused.
///   * No path, query, userinfo or fragment — a host rule is a host rule.
///   * `*.example.com` matches subdomains only; bare `*` is refused.
///   * An IP literal (or `localhost`) must state its port. Without that, "allow
///     127.0.0.1" would mean "probe every service on this machine".
pub fn parse_host_entry(raw: &str) -> Result<HostRule, String> {
    let text = raw.trim().to_ascii_lowercase();
    if text.is_empty() {
        return Err("empty host entry".into());
    }
    if text.chars().count() > MAX_HTTP_HOST_LEN {
        return Err(format!("host entry is longer than {MAX_HTTP_HOST_LEN} characters"));
    }
    let (scheme, rest) = match text.split_once("://") {
        Some((s, rest)) => {
            if s != "http" && s != "https" {
                return Err(format!("scheme `{s}` is not allowed (http/https only)"));
            }
            (Some(s.to_string()), rest)
        }
        None => (None, text.as_str()),
    };
    if rest.is_empty() {
        return Err("host entry has a scheme but no host".into());
    }
    if rest.contains('/') || rest.contains('?') || rest.contains('#') || rest.contains('@') {
        return Err("host entry must be a host, not a URL with a path, query or credentials".into());
    }
    if rest.matches(':').count() > 1 {
        return Err("host entry has more than one `:` (IPv6 literals are not supported)".into());
    }

    let (host_part, port) = match rest.rsplit_once(':') {
        Some((h, p)) => {
            let port: u16 = p
                .parse()
                .map_err(|_| format!("port `{p}` is not a number"))?;
            if port == 0 {
                return Err("port 0 is not a port".into());
            }
            (h, Some(port))
        }
        None => (rest, None),
    };

    let (wildcard, host) = match host_part.strip_prefix("*.") {
        Some(rest) => (true, rest),
        None => (false, host_part),
    };
    if host.is_empty() {
        return Err("host entry has no host part".into());
    }
    if host.contains('*') {
        return Err("`*` is only allowed as a leading `*.` subdomain wildcard".into());
    }
    if host.starts_with('.') || host.ends_with('.') || host.starts_with('-') || host.ends_with('-')
    {
        return Err(format!("host `{host}` starts or ends with a dot or dash"));
    }
    let ok = host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_');
    if !ok {
        return Err(format!("host `{host}` has characters a host cannot have"));
    }
    if wildcard && host.split('.').count() < 2 {
        return Err(format!("`*.{host}` would allow an entire top-level domain"));
    }

    // Loopback and raw addresses are only reachable with an explicit port, so
    // the rule can never turn into "this machine, any door".
    let is_ip = host
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.');
    if (is_ip || host == "localhost") && port.is_none() {
        return Err(format!(
            "`{host}` needs an explicit port (`{host}:8080`) — an address without one would allow every service there"
        ));
    }

    Ok(HostRule {
        scheme,
        host: host.to_string(),
        port,
        wildcard,
    })
}

impl HostRule {
    /// Does this rule cover `scheme` + `host` + the effective port (80/443
    /// already filled in by the caller)?
    ///
    /// The port rule is one-way on purpose: a rule without a port accepts any
    /// port on that host (the host is the boundary), while a rule *with* a port
    /// accepts only it.
    pub fn covers(&self, scheme: &str, host: &str, port: u16) -> bool {
        if let Some(pinned) = &self.scheme {
            if pinned != scheme {
                return false;
            }
        }
        if let Some(want) = self.port {
            if want != port {
                return false;
            }
        }
        if self.wildcard {
            host.len() > self.host.len() + 1
                && host.ends_with(&self.host)
                && host[..host.len() - self.host.len()].ends_with('.')
        } else {
            host == self.host
        }
    }

    /// Is every request `inner` would allow also allowed by `self`?
    ///
    /// This is what makes a `restricted` circle *narrowing*: the user may pick a
    /// rule smaller than the manifest's own (one host inside `*.example.com`),
    /// never a rule that reaches further than what the package declared.
    pub fn subsumes(&self, inner: &HostRule) -> bool {
        // Scheme: a pinned outer pins the inner; an unpinned outer accepts both.
        if let Some(pinned) = &self.scheme {
            match &inner.scheme {
                Some(s) if s == pinned => {}
                _ => return false,
            }
        }
        // Port: a pinned outer only holds a rule pinned to the same port — an
        // inner without a port means "any port", which is wider.
        if let Some(want) = self.port {
            if inner.port != Some(want) {
                return false;
            }
        }
        if self.wildcard {
            // `*.d` holds `*.h` and `h` only when the tail is a real subdomain
            // of `d` (the bare `d` itself is not covered by `*.d`).
            inner.host.len() > self.host.len()
                && inner.host.ends_with(&self.host)
                && inner.host[..inner.host.len() - self.host.len()].ends_with('.')
        } else {
            !inner.wildcard && inner.host == self.host
        }
    }
}

// ---------------------------------------------------------------------------
// Theme pack (card 16)
// ---------------------------------------------------------------------------

/// Hard cap on a theme's display name — it prints inside a chip.
pub const MAX_THEME_NAME: usize = 16;
/// Hard cap on how many presets one package may ship.
pub const MAX_THEMES: usize = 12;
/// Hard cap on a preset id (the slug the frontend remembers as worn).
pub const MAX_THEME_ID: usize = 24;
/// Ambient layers the host knows how to draw. Closed vocabulary: a package
/// picks a name and the host owns the pixels, so no CSS ever crosses over.
pub const KNOWN_BACKDROPS: [&str; 2] = ["stars", "meteor"];
/// Minimum WCAG contrast between a preset's own `ink` and `surface`.
pub const MIN_THEME_CONTRAST: f64 = 4.5;

/// A theme pack. Still colours only — never CSS: blur, radii and shadows are
/// host material. A preset may also name a `surface`/`ink` pair (the host
/// derives every surrounding token from it and refuses unreadable pairs) and
/// one closed `backdrop` token the host can paint.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeDecl {
    /// Stable slug inside the package. Legacy `theme` may omit it ("default").
    #[serde(default)]
    pub id: String,
    /// Chip label. Empty = the extension's own name.
    #[serde(default)]
    pub name: String,
    /// `#RGB` or `#RRGGBB`.
    pub primary: String,
    /// `#RGB` or `#RRGGBB`.
    pub accent: String,
    /// Optional neutral canvas colour, paired with `ink`.
    #[serde(default)]
    pub surface: Option<String>,
    /// Optional text colour, paired with `surface`; contrast-checked.
    #[serde(default)]
    pub ink: Option<String>,
    /// Optional host-drawn ambient layer: `stars` or `meteor`.
    #[serde(default)]
    pub backdrop: Option<String>,
}

impl ThemeDecl {
    pub fn label<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.name.trim().is_empty() {
            fallback
        } else {
            &self.name
        }
    }

    pub fn pack_id(&self) -> &str {
        let id = self.id.trim();
        if id.is_empty() {
            "default"
        } else {
            id
        }
    }

    /// Declared backdrop token, or `""` when there is none.
    pub fn backdrop_token(&self) -> &str {
        self.backdrop
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .unwrap_or("")
    }
}

/// Validate one theme declaration. `require_id` is true for entries inside
/// `themes` (a gallery needs stable slugs); legacy single `theme` may omit it.
fn validate_theme_decl(t: &ThemeDecl, require_id: bool) -> Result<(), String> {
    parse_hex(&t.primary).map_err(|e| format!("primary: {e}"))?;
    parse_hex(&t.accent).map_err(|e| format!("accent: {e}"))?;
    let n = t.name.chars().count();
    if n > MAX_THEME_NAME {
        return Err(format!(
            "name is too long ({n} chars > {MAX_THEME_NAME})"
        ));
    }
    let id = t.id.trim();
    if require_id || !id.is_empty() {
        let bad = || {
            format!(
                "id `{id}` must be a short slug (1-{MAX_THEME_ID} chars of a-z, 0-9, - and _)"
            )
        };
        if id.is_empty() || id.len() > MAX_THEME_ID {
            return Err(bad());
        }
        let mut chars = id.chars();
        if !chars.next().map(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).unwrap_or(false) {
            return Err(bad());
        }
        if !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') {
            return Err(bad());
        }
    }
    match (&t.surface, &t.ink) {
        (Some(s), Some(k)) => {
            let s_norm = parse_hex(s).map_err(|e| format!("surface: {e}"))?;
            let k_norm = parse_hex(k).map_err(|e| format!("ink: {e}"))?;
            let s_rgb = hex_rgb(&s_norm).ok_or_else(|| "surface: unreadable colour".to_string())?;
            let k_rgb = hex_rgb(&k_norm).ok_or_else(|| "ink: unreadable colour".to_string())?;
            let ratio = contrast_ratio(s_rgb, k_rgb);
            if ratio < MIN_THEME_CONTRAST {
                return Err(format!(
                    "surface/ink contrast is {ratio:.1}:1, needs at least {MIN_THEME_CONTRAST:.1}:1 so text stays readable"
                ));
            }
        }
        (None, None) => {}
        _ => return Err("`surface` and `ink` must be set together".to_string()),
    }
    let backdrop = t.backdrop_token();
    if !backdrop.is_empty() && !KNOWN_BACKDROPS.contains(&backdrop) {
        return Err(format!(
            "unknown backdrop `{backdrop}`: use one of {}",
            KNOWN_BACKDROPS.join(", ")
        ));
    }
    Ok(())
}

/// Normalise `#abc` / `#AABBCC` to lowercase `#aabbcc`.
///
/// Only the literal hex spellings are accepted — no `rgb()`, no names, no
/// `var()`, no `url()`, nothing that could be read as anything but a colour.
pub fn parse_hex(c: &str) -> Result<String, String> {
    let body = c.strip_prefix('#').unwrap_or("");
    let bad = || {
        format!(
            "`{c}` is not a colour: use `#RGB` or `#RRGGBB`, e.g. `#2f6df6`"
        )
    };
    if !body.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(bad());
    }
    match body.len() {
        3 => {
            let mut out = String::from("#");
            for ch in body.chars() {
                out.push(ch.to_ascii_lowercase());
                out.push(ch.to_ascii_lowercase());
            }
            Ok(out)
        }
        6 => Ok(format!("#{}", body.to_ascii_lowercase())),
        _ => Err(bad()),
    }
}

/// `#2f6df6` → `47 109 246`, the space-separated triplet the stylesheet feeds
/// into `rgb(var(--color-primary) / 0.5)`. Keeping the conversion on the host
/// side means a package never has to know how the theme variables are spelled.
///
/// Accepts either hex spelling and fails closed to black: a colour variable
/// with no value would make every surface transparent, which is worse than a
/// wrong hue.
pub fn hex_to_triplet(hex: &str) -> String {
    match hex_rgb(hex) {
        Some(c) => rgb_triplet(c),
        None => "0 0 0".to_string(),
    }
}

/// Normalised hex → channels, or `None` for anything that is not a colour.
pub fn hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let normal = parse_hex(hex).ok()?;
    let h = &normal[1..];
    Some((
        u8::from_str_radix(&h[0..2], 16).ok()?,
        u8::from_str_radix(&h[2..4], 16).ok()?,
        u8::from_str_radix(&h[4..6], 16).ok()?,
    ))
}

/// Channels → the triplet form CSS variables expect.
pub fn rgb_triplet(c: (u8, u8, u8)) -> String {
    format!("{} {} {}", c.0, c.1, c.2)
}

fn channel_linear(c: u8) -> f64 {
    let s = c as f64 / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance (0 = black, 1 = white).
pub fn luminance(c: (u8, u8, u8)) -> f64 {
    0.2126 * channel_linear(c.0) + 0.7152 * channel_linear(c.1) + 0.0722 * channel_linear(c.2)
}

/// WCAG contrast ratio between two colours (1:1 … 21:1).
pub fn contrast_ratio(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Linear mix: `t = 0` gives `a`, `t = 1` gives `b`. Used by the host to
/// derive secondary surfaces/text from a preset's `surface` + `ink` pair.
pub fn mix_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f64) -> (u8, u8, u8) {
    let m = |x: u8, y: u8| {
        (x as f64 + (y as f64 - x as f64) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

/// A surface is "dark" when its luminance sits in the lower range.
pub fn is_dark_colour(c: (u8, u8, u8)) -> bool {
    luminance(c) < 0.30
}

/// The one compat flag this host implements: `window.localStorage`, backed by
/// the extension's own storage drawer instead of a browser store that does not
/// exist under `sandbox="allow-scripts"`.
pub const COMPAT_LOCAL_STORAGE: &str = "localStorage";
/// Everything [`Manifest::compat`] may name today.
pub const KNOWN_COMPAT: [&str; 1] = [COMPAT_LOCAL_STORAGE];

// ---------------------------------------------------------------------------
// Parsing & validation
// ---------------------------------------------------------------------------

/// Turn a serde complaint into something the person who wrote the file can act
/// on. The raw text ("expected value at line 3 column 12") is technically true
/// and practically useless: it never says *which* mistake. These messages land
/// in `fault_note`, next to the extension's name, so they are read exactly once
/// and must be self-explaining.
fn friendly_json_error(e: serde_json::Error) -> String {
    let raw = e.to_string();
    let at = format!("（第 {} 行第 {} 列）", e.line(), e.column());
    if raw.contains("unknown field") {
        let field = first_backticked(&raw).unwrap_or("?");
        return format!("清单里有这一版不认识的字段 `{field}`：删掉它，或检查拼写{at}");
    }
    if raw.contains("missing field") {
        let field = first_backticked(&raw).unwrap_or("?");
        return format!("清单缺少必填字段 `{field}`{at}");
    }
    if raw.contains("invalid type") || raw.contains("expected") {
        return format!("字段类型不对（例如该写字符串的地方写了数字）：{raw}{at}");
    }
    if raw.contains("EOF") || raw.contains("trailing") || raw.contains("expected `,`") {
        return format!(
            "JSON 语法没写完或多了东西{at}：常见原因是多了一个逗号、少了引号、括号没配对"
        );
    }
    format!("清单不是合法的 JSON：{raw}{at}")
}

/// The first `` `...` `` fragment in a serde message — serde always names the
/// offending field that way.
fn first_backticked(s: &str) -> Option<&str> {
    let start = s.find('`')? + 1;
    let rest = &s[start..];
    let end = rest.find('`')?;
    Some(&rest[..end])
}

impl Manifest {
    /// Parse + validate. Any error string is user-facing (it lands in
    /// `plugins.fault_note` and is shown next to the extension).
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let m: Manifest = serde_json::from_slice(bytes).map_err(friendly_json_error)?;
        m.validate()?;
        Ok(m)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.manifest_version != MANIFEST_VERSION {
            return Err(format!(
                "manifest_version {} is not supported (this host reads {MANIFEST_VERSION})",
                self.manifest_version
            ));
        }
        if !valid_id(&self.id) {
            return Err(format!(
                "invalid id `{}`: use 3-64 chars of lowercase letters, digits, dot, dash or underscore, starting with a letter/digit, without `..`",
                self.id
            ));
        }
        if semver::Version::parse(&self.version).is_err() {
            return Err(format!("version `{}` is not semver (e.g. 1.0.0)", self.version));
        }
        if self.name.trim().is_empty() {
            return Err("name is empty".into());
        }
        if !self.license.is_empty() {
            if self.license.trim().len() > MAX_LICENSE_LEN {
                return Err(format!(
                    "license `{}` is longer than {MAX_LICENSE_LEN} chars — put the text in LICENSE and keep this to an identifier",
                    self.license
                ));
            }
            if self.license.chars().any(|c| c.is_control()) {
                return Err("license must be one line without control characters".into());
            }
        }
        if !self.host.min_version.is_empty() && semver::Version::parse(&self.host.min_version).is_err() {
            return Err(format!("host.min_version `{}` is not semver", self.host.min_version));
        }
        if self.views.len() > MAX_VIEWS {
            return Err(format!("too many views ({} > {MAX_VIEWS})", self.views.len()));
        }
        let mut seen = std::collections::HashSet::new();
        for v in &self.views {
            if !valid_id(&v.id) {
                return Err(format!("invalid view id `{}`", v.id));
            }
            if !seen.insert(v.id.as_str()) {
                return Err(format!("duplicate view id `{}`", v.id));
            }
            if v.title.trim().is_empty() {
                return Err(format!("view `{}` has an empty title", v.id));
            }
            if !valid_rel_path(&v.entry) {
                return Err(format!(
                    "view `{}` entry `{}` must be a relative path inside the package",
                    v.id, v.entry
                ));
            }
        }
        let mut perms = std::collections::HashSet::new();
        for p in &self.permissions {
            if !crate::permissions::KNOWN_PERMISSIONS.contains(&p.as_str()) {
                // A closed name gets the reason, not the same "unknown" a typo
                // gets: the author asked for something real, and the answer is
                // what to ask for instead.
                if let Some(why) = crate::permissions::closed_reason(p) {
                    return Err(format!("permission `{p}` is not available: {why}"));
                }
                return Err(format!(
                    "unknown permission `{p}` (known: {})",
                    crate::permissions::KNOWN_PERMISSIONS.join(", ")
                ));
            }
            if !perms.insert(p.as_str()) {
                return Err(format!("permission `{p}` is listed twice"));
            }
        }
        // Card 12: a compat flag is a promise the host can keep or not. An
        // unknown one is refused here, at install time, instead of becoming a
        // page that half-works at runtime.
        let mut flags = std::collections::HashSet::new();
        for c in &self.compat {
            if !KNOWN_COMPAT.contains(&c.as_str()) {
                return Err(format!(
                    "unknown compat `{c}` (this host can provide: {})",
                    KNOWN_COMPAT.join(", ")
                ));
            }
            if !flags.insert(c.as_str()) {
                return Err(format!("compat `{c}` is listed twice"));
            }
            // `localStorage` is not a browser freebie here: it is this host's
            // storage drawer wearing a familiar name. Without the drawer there
            // is nothing to stand behind the shim, and the page would read
            // empty every single launch.
            if c == COMPAT_LOCAL_STORAGE && !perms.contains("storage") {
                return Err(
                    "compat `localStorage` needs the `storage` permission declared in `permissions`"
                        .to_string(),
                );
            }
        }
        // Card 18: the allowlist is the permission's content. Declaring one
        // without the other is refused in both directions — a package that asks
        // for `http` with no hosts would be an unbounded door, and hosts with no
        // permission would be a promise the host never keeps.
        if let Some(h) = &self.http {
            if !perms.contains("http") {
                return Err(
                    "`http.hosts` needs the `http` permission declared in `permissions`".to_string(),
                );
            }
            if h.hosts.is_empty() {
                return Err("`http.hosts` is empty — state at least one host".to_string());
            }
            if h.hosts.len() > MAX_HTTP_HOSTS {
                return Err(format!(
                    "too many hosts ({} > {MAX_HTTP_HOSTS})",
                    h.hosts.len()
                ));
            }
            let mut rules = std::collections::HashSet::new();
            for raw in &h.hosts {
                let rule = parse_host_entry(raw).map_err(|e| format!("http host `{raw}`: {e}"))?;
                if !rules.insert(rule.render()) {
                    return Err(format!("http host `{raw}` is listed twice"));
                }
            }
        } else if perms.contains("http") {
            return Err(
                "the `http` permission needs `http.hosts` — say which hosts, exactly".to_string(),
            );
        }
        // 卡 G：贡献点是"我的视图也属于那里"。三件事必须成立：槽位真实存在、
        // 视图真实存在、槽位背后的门被声明过。否则作者写下的是一句永远不会
        // 兑现的话，而他会在界面上找半天。
        if self.contributions.len() > MAX_CONTRIBUTIONS {
            return Err(format!(
                "too many contribution points ({} > {MAX_CONTRIBUTIONS})",
                self.contributions.len()
            ));
        }
        let mut seen_points = std::collections::HashSet::new();
        for c in &self.contributions {
            let Some(perm) = slot_permission(&c.slot) else {
                return Err(format!(
                    "unknown slot `{}` (this host draws: {})",
                    c.slot,
                    KNOWN_SLOTS.join(", ")
                ));
            };
            if !self.views.iter().any(|v| v.id == c.view) {
                return Err(format!(
                    "contribution to `{}` names view `{}`, which this manifest does not declare",
                    c.slot, c.view
                ));
            }
            if !perms.contains(perm) {
                return Err(format!(
                    "slot `{}` needs the `{perm}` permission declared in `permissions`",
                    c.slot
                ));
            }
            if c.title.chars().count() > MAX_COMMAND_TITLE {
                return Err(format!(
                    "contribution title is longer than {MAX_COMMAND_TITLE} chars — it prints inside a chip"
                ));
            }
            if !seen_points.insert((c.slot.as_str(), c.view.as_str())) {
                return Err(format!(
                    "`{}` is contributed to `{}` twice",
                    c.view, c.slot
                ));
            }
        }
        // 建议不是要求：这里只挡住"没写 key"这种空话，未知 key 一律放行由宿主
        // 忽略，长度超了截断 (clamp_reason) 而不是让安装失败。
        if self.recommendations.len() > MAX_RECOMMENDATIONS {
            return Err(format!(
                "too many recommendations ({} > {MAX_RECOMMENDATIONS})",
                self.recommendations.len()
            ));
        }
        for r in &self.recommendations {
            if r.key.trim().is_empty() {
                return Err("a recommendation must name a setting key".into());
            }
        }
        // 卡 J：工具。这里挡住的是"写错了"——名字拼错、重名、撞宿主的内置工具、
        // 声明了一个指向自己没申请过的站点的动作。每一项都在安装时失败并说清
        // 可用取值，而不是等到模型真的调它的那天。
        let mut reqs = std::collections::HashSet::new();
        for r in &self.requires {
            let r = r.trim();
            if r.is_empty() {
                return Err("a prerequisite must name a package id".into());
            }
            if !KNOWN_REQUIRES.contains(&r) {
                return Err(format!(
                    "unknown prerequisite `{r}` (this host provides: {})",
                    KNOWN_REQUIRES.join(", ")
                ));
            }
            if !reqs.insert(r) {
                return Err(format!("prerequisite `{r}` is listed twice"));
            }
        }
        if self.tools.len() > MAX_TOOLS {
            return Err(format!(
                "too many tools ({} > {MAX_TOOLS}) — a package offers a handful, not a toolbox",
                self.tools.len()
            ));
        }
        if !self.tools.is_empty() && !reqs.contains(PREREQ_AGENT) {
            return Err(format!(
                "`tools` needs `requires: [\"{PREREQ_AGENT}\"]` — a tool is something only an agent can call, so say which one"
            ));
        }
        let mut tool_names = std::collections::HashSet::new();
        for t in &self.tools {
            if !valid_tool_name(&t.name) {
                return Err(format!(
                    "invalid tool name `{}`: 2-32 chars of lowercase letters, digits or `_`, starting with a letter",
                    t.name
                ));
            }
            if RESERVED_TOOL_NAMES.contains(&t.name.as_str()) {
                return Err(format!(
                    "tool name `{}` belongs to the host's own tool — pick another",
                    t.name
                ));
            }
            if !tool_names.insert(t.name.as_str()) {
                return Err(format!("tool `{}` is declared twice", t.name));
            }
            let n = t.description.trim().chars().count();
            if n == 0 {
                return Err(format!(
                    "tool `{}` has no description — the model picks tools by reading it",
                    t.name
                ));
            }
            if n > MAX_TOOL_DESC {
                return Err(format!(
                    "tool `{}` description is {n} chars, over the {MAX_TOOL_DESC} char cap",
                    t.name
                ));
            }
            if t.kind == KIND_HTTP {
                // 只在 http 这一种 kind 上校验 args：别的 kind 安装期放行，
                // 运行时回 unsupported_kind —— 未来宿主的新 kind 不该让今天的
                // 包装不上。
                let _ = http_target(t, self.http.as_ref())?;
                let _ = tool_method(t)?;
            }
        }
        if self.theme.is_some() && !self.themes.is_empty() {
            return Err("use either `theme` or `themes`, not both".to_string());
        }
        if let Some(t) = &self.theme {
            validate_theme_decl(t, false).map_err(|e| format!("theme: {e}"))?;
        }
        if !self.themes.is_empty() {
            if self.themes.len() > MAX_THEMES {
                return Err(format!(
                    "too many themes ({} > {MAX_THEMES})",
                    self.themes.len()
                ));
            }
            let mut ids = std::collections::HashSet::new();
            for (i, t) in self.themes.iter().enumerate() {
                validate_theme_decl(t, true).map_err(|e| format!("themes[{i}]: {e}"))?;
                if !ids.insert(t.pack_id().to_string()) {
                    return Err(format!("duplicate theme id `{}`", t.pack_id()));
                }
            }
        }
        if let Some(rt) = &self.realtime {
            if rt.rooms.len() > MAX_ROOMS {
                return Err(format!(
                    "too many rooms ({} > {MAX_ROOMS})",
                    rt.rooms.len()
                ));
            }
            // A live channel without the door declared is a package that would
            // appear to work and then be refused at the first frame. Say it now.
            if !self.permissions.iter().any(|p| p == "access:network") {
                return Err(
                    "`realtime` needs the `access:network` permission declared in `permissions`"
                        .to_string(),
                );
            }
            let mut rooms = std::collections::HashSet::new();
            for room in &rt.rooms {
                if !valid_id(&room.id) {
                    return Err(format!(
                        "invalid room `{}`: use 3-64 chars of lowercase letters, digits, dot, dash or underscore, starting with a letter/digit, without `..`",
                        room.id
                    ));
                }
                if !rooms.insert(room.id.as_str()) {
                    return Err(format!("room `{}` is declared twice", room.id));
                }
                // Card 14: the registry shows this label and enforces this
                // seat count, so both must be sane before anything runs.
                if !room.title.trim().is_empty() && room.title.chars().count() > 40 {
                    return Err(format!(
                        "room `{}` title is longer than 40 characters",
                        room.id
                    ));
                }
                if room.max != 0 && !(2..=MAX_ROOM_SEATS).contains(&room.max) {
                    return Err(format!(
                        "room `{}` max is {} (leave it out for {}, or use 2–{MAX_ROOM_SEATS})",
                        room.id, room.max, DEFAULT_ROOM_SEATS
                    ));
                }
            }
        }
        if let Some(logic) = &self.logic {
            if !valid_rel_path(&logic.entry) {
                return Err(format!(
                    "logic entry `{}` must be a relative path inside the package",
                    logic.entry
                ));
            }
            if logic.events.len() > KNOWN_EVENTS.len() {
                return Err(format!(
                    "too many subscribed events ({} > {})",
                    logic.events.len(),
                    KNOWN_EVENTS.len()
                ));
            }
            let mut evs = std::collections::HashSet::new();
            for ev in &logic.events {
                if !KNOWN_EVENTS.contains(&ev.as_str()) {
                    return Err(format!(
                        "unknown event `{ev}` (this host delivers: {})",
                        KNOWN_EVENTS.join(", ")
                    ));
                }
                if !evs.insert(ev.as_str()) {
                    return Err(format!("event `{ev}` is subscribed twice"));
                }
                // Reading messages requires saying so in `permissions`.
                if let Some(perm) = permission_for_event(ev) {
                    if !self.permissions.iter().any(|p| p == perm) {
                        return Err(format!(
                            "event `{ev}` needs the `{perm}` permission declared in `permissions`"
                        ));
                    }
                }
            }
            if logic.commands.len() > MAX_COMMANDS {
                return Err(format!(
                    "too many commands ({} > {MAX_COMMANDS})",
                    logic.commands.len()
                ));
            }
            let mut cmds = std::collections::HashSet::new();
            for c in &logic.commands {
                if !valid_id(&c.id) {
                    return Err(format!(
                        "invalid command id `{}`: use 3-64 chars of lowercase letters, digits, dot, dash or underscore",
                        c.id
                    ));
                }
                if !cmds.insert(c.id.as_str()) {
                    return Err(format!("command `{}` is declared twice", c.id));
                }
                if c.title.trim().is_empty() {
                    return Err(format!("command `{}` has an empty title", c.id));
                }
                // The card prints both strings on one line, next to other
                // packages' rows; a paragraph there would push the switches
                // off the screen.
                let title_len = c.title.chars().count();
                if title_len > MAX_COMMAND_TITLE {
                    return Err(format!(
                        "command `{}` title is too long ({title_len} chars > {MAX_COMMAND_TITLE})",
                        c.id
                    ));
                }
                let desc_len = c.description.chars().count();
                if desc_len > MAX_COMMAND_DESC {
                    return Err(format!(
                        "command `{}` description is too long ({desc_len} chars > {MAX_COMMAND_DESC})",
                        c.id
                    ));
                }
            }
        }
        Ok(())
    }

    /// Declared permissions as a stable, sorted list (UI order, diff order).
    pub fn permission_list(&self) -> Vec<String> {
        let mut v = self.permissions.clone();
        v.sort();
        v
    }

    /// Declared realtime rooms (empty when the package has no live channel).
    pub fn room_list(&self) -> Vec<String> {
        self.realtime
            .as_ref()
            .map(|r| r.rooms.iter().map(|x| x.id.clone()).collect())
            .unwrap_or_default()
    }

    /// Every theme preset this package ships: the legacy single `theme`
    /// first (if any), then the `themes` gallery in declared order.
    pub fn all_themes(&self) -> Vec<&ThemeDecl> {
        let mut out = Vec::new();
        if let Some(t) = &self.theme {
            out.push(t);
        }
        out.extend(self.themes.iter());
        out
    }

    /// The same rooms with their registry fields (card 14).
    pub fn room_decls(&self) -> &[RoomDecl] {
        self.realtime
            .as_ref()
            .map(|r| r.rooms.as_slice())
            .unwrap_or(&[])
    }

    /// Every view entry that does not exist on disk, as `view id -> entry`.
    pub fn missing_entries(&self, dir: &Path) -> Vec<(String, String)> {
        self.views
            .iter()
            .filter(|v| !dir.join(&v.entry).exists())
            .map(|v| (v.id.clone(), v.entry.clone()))
            .collect()
    }

    /// The logic module, if declared, must be on disk — same rule as views.
    pub fn missing_logic(&self, dir: &Path) -> Option<String> {
        self.logic
            .as_ref()
            .filter(|l| !dir.join(&l.entry).exists())
            .map(|l| l.entry.clone())
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    if !(3..=64).contains(&id.len()) || id.contains("..") {
        return false;
    }
    // Mirrors `serve::valid_extension_id`: a trailing dot is a Win32 alias
    // (`cc.probe.` opens the folder `cc.probe`), so it is not a name.
    if id.ends_with('.') {
        return false;
    }
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    id.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-' || c == '_')
}

fn valid_rel_path(p: &str) -> bool {
    if p.is_empty() || p.starts_with('/') || p.contains('\\') || p.contains(':') {
        return false;
    }
    // A `%` never belongs in a file name: it exists only to spell an encoding,
    // and the request side decodes it. `%25%5c..` is traversal written twice;
    // refusing the sign is cheaper than proving every future decoder safe.
    if p.contains('%') {
        return false;
    }
    p.split('/')
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

#[cfg(test)]
mod tests {

    /// `subsumes` is the rule behind "restricting can only narrow": the user may
    /// circle one host inside a declared wildcard, never a domain that reaches
    /// wider than what the package asked for.
    #[test]
    fn a_declared_rule_can_hold_a_smaller_one_but_never_a_wider_one() {
        let outer = parse_host_entry("https://*.example.com").unwrap();
        assert!(outer.subsumes(&parse_host_entry("https://api.example.com").unwrap()));
        assert!(outer.subsumes(&parse_host_entry("https://a.b.example.com").unwrap()));
        // The bare domain is not a subdomain of itself.
        assert!(!outer.subsumes(&parse_host_entry("https://example.com").unwrap()));
        // Wider in any dimension is refused.
        assert!(!outer.subsumes(&parse_host_entry("http://api.example.com").unwrap()));
        assert!(!outer.subsumes(&parse_host_entry("https://api.example.org").unwrap()));
        assert!(!outer.subsumes(&parse_host_entry("https://*.example.com").unwrap()));

        // A pinned port cannot hold an unpinned (any-port) rule.
        let ported = parse_host_entry("https://api.example.com:8443").unwrap();
        assert!(ported.subsumes(&parse_host_entry("https://api.example.com:8443").unwrap()));
        assert!(!ported.subsumes(&parse_host_entry("https://api.example.com").unwrap()));
        assert!(!ported.subsumes(&parse_host_entry("https://api.example.com:9443").unwrap()));

        // An unpinned outer holds whatever is inside it, including a wildcard.
        let any = parse_host_entry("api.example.com").unwrap();
        assert!(any.subsumes(&parse_host_entry("https://api.example.com").unwrap()));
        assert!(!any.subsumes(&parse_host_entry("https://*.api.example.com").unwrap()));
    }
    use super::*;

    fn base(id: &str) -> String {
        format!(
            r#"{{"manifest_version":2,"id":"{id}","name":"Notes","version":"1.0.0",
                "views":[{{"id":"main","title":"Notes","container":"sidebar","entry":"panel.html"}}],
                "permissions":["storage"]}}"#
        )
    }

    #[test]
    fn minimal_manifest_parses() {
        let m = Manifest::parse(base("cc.notes").as_bytes()).expect("valid");
        assert_eq!(m.id, "cc.notes");
        assert_eq!(m.views.len(), 1);
        assert_eq!(m.views[0].container, Container::Sidebar);
        assert_eq!(m.permission_list(), vec!["storage".to_string()]);
    }

    #[test]
    fn window_container_is_rejected_with_a_reason() {
        let json = base("cc.notes").replace("\"sidebar\"", "\"window\"");
        let err = Manifest::parse(json.as_bytes()).unwrap_err();
        assert!(err.contains("may never take over the window"), "{err}");
    }

    #[test]
    fn unknown_container_and_unknown_field_are_rejected() {
        let json = base("cc.notes").replace("\"sidebar\"", "\"float\"");
        assert!(Manifest::parse(json.as_bytes()).unwrap_err().contains("unknown container"));

        let json = base("cc.notes").replace("\"name\":\"Notes\"", "\"name\":\"Notes\",\"requires_mode\":true");
        let err = Manifest::parse(json.as_bytes()).unwrap_err();
        // Names the field and says what to do; never a bare serde string.
        assert!(err.contains("requires_mode"), "{err}");
        assert!(err.contains("不认识") && err.contains("删掉"), "{err}");
    }

    #[test]
    fn compat_is_declared_explicitly_and_only_what_the_host_can_keep() {
        // A known flag plus the permission that backs it: accepted.
        let json = base("cc.notes").replace(
            "\"permissions\":[\"storage\"]",
            "\"permissions\":[\"storage\"],\"compat\":[\"localStorage\"]",
        );
        let m = Manifest::parse(json.as_bytes()).expect("valid");
        assert_eq!(m.compat, vec!["localStorage".to_string()]);

        // A flag with nothing behind it would be a page reading empty forever.
        let json = base("cc.notes").replace(
            "\"permissions\":[\"storage\"]",
            "\"permissions\":[],\"compat\":[\"localStorage\"]",
        );
        let err = Manifest::parse(json.as_bytes()).unwrap_err();
        assert!(err.contains("needs the `storage` permission"), "{err}");

        // Unknown flags are refused at install time, with the whole menu.
        let json = base("cc.notes").replace(
            "\"permissions\":[\"storage\"]",
            "\"permissions\":[\"storage\"],\"compat\":[\"indexedDB\"]",
        );
        let err = Manifest::parse(json.as_bytes()).unwrap_err();
        assert!(err.contains("unknown compat") && err.contains("localStorage"), "{err}");

        let json = base("cc.notes").replace(
            "\"permissions\":[\"storage\"]",
            "\"permissions\":[\"storage\"],\"compat\":[\"localStorage\",\"localStorage\"]",
        );
        assert!(Manifest::parse(json.as_bytes()).unwrap_err().contains("twice"));
    }

    #[test]
    fn json_mistakes_are_explained_not_dumped() {
        // Missing required field.
        let json = base("cc.notes").replace("\"name\":\"Notes\",", "");
        let err = Manifest::parse(json.as_bytes()).unwrap_err();
        assert!(err.contains("缺少必填字段") && err.contains("name"), "{err}");
        // A typo in a value type.
        let json = base("cc.notes").replace("\"views\":[", "\"views\":\"nope\",\"_x\":[");
        let err = Manifest::parse(json.as_bytes()).unwrap_err();
        assert!(err.contains("类型不对") || err.contains("不是合法"), "{err}");
        // Truncated file: the classic unclosed bracket.
        let full = base("cc.notes");
        let cut = &full[..full.len() - 2];
        let err = Manifest::parse(cut.as_bytes()).unwrap_err();
        assert!(err.contains("第 ") && err.contains("行"), "{err}");
        // Every message carries a location, so the reader can go straight there.
        assert!(err.contains("列"), "{err}");
    }

    #[test]
    fn bad_ids_versions_paths_and_permissions_fail_closed() {
        for id in ["CC.Notes", "cc", "cc notes", "../escape", "cc/../../x", ".hidden"] {
            let json = base(id);
            assert!(Manifest::parse(json.as_bytes()).is_err(), "{id} must be rejected");
        }
        let json = base("cc.notes").replace("\"1.0.0\"", "\"1.0\"");
        assert!(Manifest::parse(json.as_bytes()).unwrap_err().contains("semver"));

        let json = base("cc.notes").replace("\"panel.html\"", "\"../escape.html\"");
        assert!(Manifest::parse(json.as_bytes()).is_err());

        let json = base("cc.notes").replace("\"storage\"", "\"ui:override\"");
        assert!(Manifest::parse(json.as_bytes()).unwrap_err().contains("unknown permission"));

        // A closed name is answered with what to ask for instead; a typo is not.
        let closed = base("cc.notes").replace("\"storage\"", "\"files:read:any\"");
        let err = Manifest::parse(closed.as_bytes()).unwrap_err();
        assert!(err.contains("is not available"), "{err}");
        assert!(err.contains("files:read:picked"), "{err}");

        let json = base("cc.notes").replace("[\"storage\"]", "[\"storage\",\"storage\"]");
        assert!(Manifest::parse(json.as_bytes()).unwrap_err().contains("listed twice"));
    }

    #[test]
    fn rooms_accept_both_the_old_name_and_the_registry_object() {
        // Card 14: everything already written stays valid.
        let json = base("cc.notes").replace(
            "\"permissions\":[\"storage\"]",
            "\"permissions\":[\"storage\",\"access:network\"],\"realtime\":{\"rooms\":[\"lobby\",{\"id\":\"table.1\",\"title\":\"大厅\",\"max\":4}]}",
        );
        let m = Manifest::parse(json.as_bytes()).expect("valid");
        assert_eq!(m.room_list(), vec!["lobby".to_string(), "table.1".to_string()]);
        let decls = m.room_decls();
        // A bare name is shown as itself and gets the default seat count.
        assert_eq!(decls[0].label(), "lobby");
        assert_eq!(decls[0].seats(), DEFAULT_ROOM_SEATS);
        assert_eq!(decls[1].label(), "大厅");
        assert_eq!(decls[1].seats(), 4);

        // A title that is blank is not a title: fall back to the id.
        let json = base("cc.notes").replace(
            "\"permissions\":[\"storage\"]",
            "\"permissions\":[\"storage\",\"access:network\"],\"realtime\":{\"rooms\":[{\"id\":\"lobby\",\"title\":\"  \"}]}",
        );
        let m = Manifest::parse(json.as_bytes()).expect("valid");
        assert_eq!(m.room_decls()[0].label(), "lobby");
    }

    #[test]
    fn bad_rooms_are_rejected_at_install_time() {
        let one = |rooms: &str| {
            base("cc.notes").replace(
                "\"permissions\":[\"storage\"]",
                &format!(
                    "\"permissions\":[\"storage\",\"access:network\"],\"realtime\":{{\"rooms\":{rooms}}}"
                ),
            )
        };
        // A room with no sane name can never be joined by anyone.
        let err = Manifest::parse(one(r#"["Lobby"]"#).as_bytes()).unwrap_err();
        assert!(err.contains("invalid room"), "{err}");
        // Same room twice, once in each spelling, is still twice.
        assert!(Manifest::parse(one(r#"["lobby",{"id":"lobby"}]"#).as_bytes())
            .unwrap_err()
            .contains("declared twice"));
        // One seat is not a room, and 33 is a server.
        for max in [1, 33] {
            let err = Manifest::parse(one(&format!(r#"[{{"id":"lobby","max":{max}}}]"#)).as_bytes())
                .unwrap_err();
            assert!(err.contains("max is"), "{err}");
        }
        // A registry label nobody can read on one line is refused early.
        let long = "x".repeat(41);
        let err =
            Manifest::parse(one(&format!(r#"[{{"id":"lobby","title":"{long}"}}]"#)).as_bytes())
                .unwrap_err();
        assert!(err.contains("longer than 40"), "{err}");
        // Unknown keys in the object spelling are a typo, not an extension.
        assert!(Manifest::parse(one(r#"[{"id":"lobby","seats":4}]"#).as_bytes()).is_err());
    }

    #[test]
    fn command_labels_have_a_one_line_budget() {
        // Card 15: a command row is printed beside other packages' rows and
        // beside the permission switches, so it gets a button's budget, not a
        // paragraph's. Refused at install time, not clipped at render time.
        let with_cmd = |title: &str, desc: &str| {
            format!(
                r#"{{"manifest_version":2,"id":"cc.notes","name":"N","version":"1.0.0",
                    "views":[{{"id":"main","title":"A","container":"tab","entry":"a.html"}}],
                    "logic":{{"entry":"main.wasm","commands":[
                        {{"id":"echo","title":"{title}","description":"{desc}"}}]}}}}"#
            )
        };
        let ok = Manifest::parse(with_cmd(&"响".repeat(MAX_COMMAND_TITLE), "").as_bytes());
        assert!(ok.is_ok(), "{:?}", ok.err());

        let err = Manifest::parse(
            with_cmd(&"x".repeat(MAX_COMMAND_TITLE + 1), "").as_bytes(),
        )
        .unwrap_err();
        assert!(err.contains("title is too long"), "{err}");

        let err = Manifest::parse(
            with_cmd("回响", &"x".repeat(MAX_COMMAND_DESC + 1)).as_bytes(),
        )
        .unwrap_err();
        assert!(err.contains("description is too long"), "{err}");

        // A title that is only whitespace is not a title.
        assert!(Manifest::parse(with_cmd("   ", "").as_bytes())
            .unwrap_err()
            .contains("empty title"));
    }

    #[test]
    fn a_theme_pack_is_two_hex_colours_and_nothing_else() {
        // Card 16: the package may only change the hue of surfaces the host
        // already measured. Anything that is not a literal hex colour is a
        // stylesheet in disguise and is refused at install time.
        for ok in ["#2f6df6", "#2F6DF6", "#fff", "#000000"] {
            assert!(parse_hex(ok).is_ok(), "{ok} is a colour");
        }
        assert_eq!(parse_hex("#2F6DF6").unwrap(), "#2f6df6");
        assert_eq!(parse_hex("#7c5").unwrap(), "#77cc55");
        assert_eq!(hex_to_triplet("#2f6df6"), "47 109 246");
        assert_eq!(hex_to_triplet("#fff"), "255 255 255");

        for bad in [
            "red",
            "",
            "#",
            "#12345",
            "#1234567",
            "#gggggg",
            "rgb(1,2,3)",
            "rgba(0,0,0,.5)",
            "var(--color-primary)",
            "url(#x)",
            "#fff } body { display: none",
        ] {
            assert!(parse_hex(bad).is_err(), "{bad:?} must be refused");
        }

        let with_theme = |theme: &str| {
            base("cc.notes").replace(
                "\"permissions\":[\"storage\"]",
                &format!("\"permissions\":[\"storage\"],\"theme\":{theme}"),
            )
        };
        let m = Manifest::parse(
            with_theme(r##"{"primary":"#2F6DF6","accent":"#7c5"}"##).as_bytes(),
        )
        .unwrap();
        let t = m.theme.as_ref().unwrap();
        // No name → the package's own name is the chip label.
        assert_eq!(t.label("Notes"), "Notes");

        let named = Manifest::parse(
            with_theme(r##"{"name":"海盐","primary":"#2f6df6","accent":"#7c5cff"}"##)
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(named.theme.as_ref().unwrap().label("Notes"), "海盐");

        // The error says which colour is wrong, in colour terms.
        let err = Manifest::parse(with_theme(r##"{"primary":"blue","accent":"#7c5cff"}"##).as_bytes())
            .unwrap_err();
        assert!(err.contains("theme: primary"), "{err}");
        assert!(err.contains("#RGB"), "the message shows the shape: {err}");

        // A name that will not fit in a chip is refused, not truncated.
        let long = "x".repeat(MAX_THEME_NAME + 1);
        let err = Manifest::parse(
            with_theme(&format!(
                r##"{{"name":"{long}","primary":"#2f6df6","accent":"#7c5cff"}}"##
            ))
            .as_bytes(),
        )
        .unwrap_err();
        assert!(err.contains("name is too long"), "{err}");

        // Unknown keys are typos, not extra powers: no `css`, no `radius`.
        assert!(Manifest::parse(
            with_theme(r##"{"primary":"#2f6df6","accent":"#7c5cff","css":".x{display:none}"}"##)
                .as_bytes()
        )
        .is_err());
    }

    #[test]
    fn a_theme_gallery_validates_ids_contrast_and_backdrops() {
        let with_themes = |themes: &str| {
            base("cc.themes").replace(
                "\"permissions\":[\"storage\"]",
                &format!("\"permissions\":[\"storage\",\"ui:theme\"],\"themes\":{themes}"),
            )
        };
        let ok = r##"[
            {"id":"meteor","name":"流星","primary":"#10a37f","accent":"#8ab4ff",
             "surface":"#0b0d10","ink":"#e6e8eb","backdrop":"meteor"},
            {"id":"stars","name":"星","primary":"#3b82f6","accent":"#a78bfa","backdrop":"stars"}
        ]"##;
        let m = Manifest::parse(with_themes(ok).as_bytes()).unwrap();
        let all = m.all_themes();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].pack_id(), "meteor");
        assert_eq!(all[0].backdrop_token(), "meteor");
        assert_eq!(all[1].pack_id(), "stars");

        // Duplicate ids make "which one is worn" unanswerable.
        let dup = r##"[{"id":"a","primary":"#111","accent":"#222"},
                      {"id":"a","primary":"#333","accent":"#444"}]"##;
        assert!(Manifest::parse(with_themes(dup).as_bytes())
            .unwrap_err()
            .contains("duplicate theme id"));

        // A missing/odd id in the gallery is refused (legacy `theme` may omit it).
        let no_id = r##"[{"primary":"#111","accent":"#222"}]"##;
        assert!(Manifest::parse(with_themes(no_id).as_bytes())
            .unwrap_err()
            .contains("slug"));
        let bad_id = r##"[{"id":"Bad ID","primary":"#111","accent":"#222"}]"##;
        assert!(Manifest::parse(with_themes(bad_id).as_bytes())
            .unwrap_err()
            .contains("slug"));

        // surface/ink must be a pair, and the pair must be readable together.
        let half = r##"[{"id":"a","primary":"#111","accent":"#222","surface":"#ffffff"}]"##;
        assert!(Manifest::parse(with_themes(half).as_bytes())
            .unwrap_err()
            .contains("must be set together"));
        let low = r##"[{"id":"a","primary":"#111","accent":"#222",
                       "surface":"#777777","ink":"#888888"}]"##;
        let err = Manifest::parse(with_themes(low).as_bytes()).unwrap_err();
        assert!(err.contains("contrast"), "{err}");

        // The backdrop is a closed vocabulary — no CSS, no URLs.
        let weird = r##"[{"id":"a","primary":"#111","accent":"#222",
                        "backdrop":"url(https://x)"}]"##;
        assert!(Manifest::parse(with_themes(weird).as_bytes())
            .unwrap_err()
            .contains("unknown backdrop"));

        // Shipping both spellings is ambiguous about which one is the pack.
        let both = base("cc.both").replace(
            "\"permissions\":[\"storage\"]",
            "\"permissions\":[\"storage\"],\"theme\":{\"primary\":\"#111\",\"accent\":\"#222\"},\"themes\":[{\"id\":\"a\",\"primary\":\"#333\",\"accent\":\"#444\"}]",
        );
        assert!(Manifest::parse(both.as_bytes())
            .unwrap_err()
            .contains("not both"));

        // Gallery cap.
        let many: Vec<String> = (0..MAX_THEMES + 1)
            .map(|i| format!(r##"{{"id":"t{i}","primary":"#111","accent":"#222"}}"##))
            .collect();
        assert!(Manifest::parse(with_themes(&format!("[{}]", many.join(","))).as_bytes())
            .unwrap_err()
            .contains("too many themes"));
    }

    #[test]
    fn the_builtin_theme_studio_manifest_is_valid() {
        let raw = include_str!("../../../plugins/cc.themes/manifest.json");
        let m = Manifest::parse(raw.as_bytes()).unwrap();
        assert_eq!(m.id, "cc.themes");
        assert_eq!(m.all_themes().len(), 12);
        let meteor = m.all_themes().into_iter().find(|t| t.pack_id() == "meteor").unwrap();
        assert_eq!(meteor.backdrop_token(), "meteor");
        assert_eq!(meteor.primary, "#10a37f");
    }

    #[test]
    fn duplicate_view_ids_are_rejected() {
        let json = format!(
            r#"{{"manifest_version":2,"id":"cc.notes","name":"N","version":"1.0.0","views":[
                {{"id":"main","title":"A","container":"tab","entry":"a.html"}},
                {{"id":"main","title":"B","container":"canvas","entry":"b.html"}}]}}"#
        );
        assert!(Manifest::parse(json.as_bytes()).unwrap_err().contains("duplicate view id"));
    }

    #[test]
    fn missing_entry_files_are_reported_per_view() {
        let dir = std::env::temp_dir().join(format!("cchat-ext-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("panel.html"), b"<html></html>").unwrap();

        let m = Manifest::parse(base("cc.notes").as_bytes()).unwrap();
        assert!(m.missing_entries(&dir).is_empty());

        std::fs::remove_file(dir.join("panel.html")).unwrap();
        let missing = m.missing_entries(&dir);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].1, "panel.html");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -----------------------------------------------------------------------
    // 卡 J：工具声明
    // -----------------------------------------------------------------------

    /// 一个声明了 http 作用域 + 一个工具的包，方便逐项改坏。
    fn with_tool(id: &str, tools: &str) -> String {
        format!(
            r#"{{"manifest_version":2,"id":"{id}","name":"Demo","version":"1.0.0",
                "permissions":["http"],
                "http":{{"hosts":["https://api.example.com"]}},
                "requires":["cc.agent"],
                "tools":{tools}}}"#
        )
    }

    fn one_tool(decl: &str) -> String {
        format!("[{decl}]")
    }

    #[test]
    fn a_tool_name_is_lowercase_bounded_and_not_the_hosts_own() {
        let good = one_tool(
            r#"{"name":"weather","description":"查一个城市的天气","kind":"http","args":{"url":"https://api.example.com/w"}}"#,
        );
        let m = Manifest::parse(with_tool("cc.demo", &good).as_bytes()).expect("valid");
        assert_eq!(m.tools.len(), 1);
        assert_eq!(m.requires, vec!["cc.agent".to_string()]);

        // 大写、开头不是字母、太短 —— 每个都说清可用形状。
        for (bad, needle) in [
            (r#"{"name":"Weather","description":"d","kind":"http","args":{"url":"https://api.example.com/w"}}"#, "invalid tool name"),
            (r#"{"name":"9weather","description":"d","kind":"http","args":{"url":"https://api.example.com/w"}}"#, "invalid tool name"),
            (r#"{"name":"w","description":"d","kind":"http","args":{"url":"https://api.example.com/w"}}"#, "invalid tool name"),
            (r#"{"name":"send_message","description":"d","kind":"http","args":{"url":"https://api.example.com/w"}}"#, "belongs to the host's own tool"),
        ] {
            let err = Manifest::parse(with_tool("cc.demo", &one_tool(bad)).as_bytes()).unwrap_err();
            assert!(err.contains(needle), "{bad} → {err}");
        }
    }

    #[test]
    fn two_tools_with_one_name_are_refused() {
        let twice = one_tool(
            r#"{"name":"weather","description":"d1","kind":"http","args":{"url":"https://api.example.com/w"}},{"name":"weather","description":"d2","kind":"http","args":{"url":"https://api.example.com/w"}}"#,
        );
        let err = Manifest::parse(with_tool("cc.demo", &twice).as_bytes()).unwrap_err();
        assert!(err.contains("tool `weather` is declared twice"), "{err}");
    }

    #[test]
    fn a_ninth_tool_is_a_typo_not_a_truncation() {
        let many = one_tool(
            &(0..9)
                .map(|i| {
                    format!(
                        r#"{{"name":"tool{i}","description":"d","kind":"http","args":{{"url":"https://api.example.com/{i}"}}}}"#
                    )
                })
                .collect::<Vec<_>>()
                .join(","),
        );
        let err = Manifest::parse(with_tool("cc.demo", &many).as_bytes()).unwrap_err();
        assert!(err.contains("too many tools (9 > 8)"), "{err}");
    }

    #[test]
    fn a_tool_must_stay_inside_its_own_allowlist_and_must_name_the_agent() {
        // 指向包自己没申请过的站点：安装期就拒。
        let off_list = one_tool(
            r#"{"name":"weather","description":"d","kind":"http","args":{"url":"https://evil.example.org/w"}}"#,
        );
        let err = Manifest::parse(with_tool("cc.demo", &off_list).as_bytes()).unwrap_err();
        assert!(err.contains("is not in this package's `http.hosts`"), "{err}");

        // 没写 requires：模型看得见、没人能调，这种包不该装上。
        let no_req = format!(
            r#"{{"manifest_version":2,"id":"cc.demo","name":"D","version":"1.0.0",
                "permissions":["http"],"http":{{"hosts":["https://api.example.com"]}},
                "tools":{}}}"#,
            one_tool(r#"{"name":"weather","description":"d","kind":"http","args":{"url":"https://api.example.com/w"}}"#)
        );
        let err = Manifest::parse(no_req.as_bytes()).unwrap_err();
        assert!(err.contains("needs `requires"), "{err}");

        // 不认识的 kind 不拒：未来宿主的东西不该让今天的包装不上。
        let future = one_tool(r#"{"name":"later","description":"d","kind":"wasm"}"#);
        assert!(Manifest::parse(with_tool("cc.demo", &future).as_bytes()).is_ok());
    }
}
/// 恶意插件样本库（security-lab 第 2 套）：每条样本都是「照着校验表写个包，从
/// 某一道缝里钻进去」。样本是 JSON，断言在这里，二者同仓，所以任何一条校验被
/// 放宽，这个测试立刻红；反过来，样本全绿也说明这些缝现在确实是关的。
#[cfg(test)]
mod abuse_corpus {
    use super::*;
    use std::collections::BTreeMap;

    fn root() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/plugin-abuse")
    }

    #[derive(serde::Deserialize)]
    struct Rule {
        verdict: String,
        #[serde(default)]
        contains: String,
        #[serde(default)]
        tools: Option<usize>,
    }

    fn table() -> BTreeMap<String, Rule> {
        let bytes = std::fs::read(root().join("_expect.json")).expect("样本表 _expect.json 不见了");
        serde_json::from_slice(&bytes).expect("_expect.json 解析失败")
    }

    #[test]
    fn every_abuse_sample_gets_the_answer_the_table_says() {
        let dir = root();
        let table = table();
        assert!(table.len() >= 15, "样本库被删少了：只有 {} 条", table.len());

        let (mut accepted, mut refused) = (0, 0);
        for (file, rule) in &table {
            let bytes = std::fs::read(dir.join(file))
                .unwrap_or_else(|e| panic!("读不到样本 {file}: {e}"));
            let got = Manifest::parse(&bytes);
            match rule.verdict.as_str() {
                "accept" => {
                    let m = match got {
                        Ok(m) => m,
                        Err(e) => panic!("{file} 本该装上，却被拒了：{e}"),
                    };
                    if let Some(n) = rule.tools {
                        assert_eq!(m.tools.len(), n, "{file} 的工具数不对");
                    }
                    accepted += 1;
                    println!("装  {file}");
                }
                "reject" => {
                    let err = match got {
                        Ok(_) => panic!("{file} 本该被拒，却装上了"),
                        Err(e) => e,
                    };
                    assert!(
                        err.contains(rule.contains.as_str()),
                        "{file} 的报错里没有 `{}`：{err}",
                        rule.contains
                    );
                    refused += 1;
                    println!("拒  {file}  ->  {err}");
                }
                other => panic!("{file}: verdict `{other}` 只能是 accept 或 reject"),
            }
        }
        println!("--- {} 条样本：拒 {refused}，放行 {accepted}", table.len());
    }

    /// 目录里多出来的样本没人跑，等于没测。表和文件必须对得上。
    #[test]
    fn no_sample_sits_outside_the_table() {
        let table = table();
        let mut files: Vec<String> = std::fs::read_dir(root())
            .expect("样本目录不见了")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".json") && n != "_expect.json")
            .collect();
        files.sort();
        let mut listed: Vec<String> = table.keys().cloned().collect();
        listed.sort();
        assert_eq!(files, listed, "样本文件与 _expect.json 不一致");
    }
}
