//! Generic permission tri-state (card 0 excision).
//!
//! Extracted verbatim from the removed `plugins/manifest.rs`: the
//! permission three-state (`allow`/`ask`/`deny`), the STATIC risk grading
//! of every known permission (code-side, never manifest-declared), the
//! tier normalization helper and the host version pin. These are generic
//! concepts independent of the plugin subsystem.
//!
//! The plugin manifest schema itself was NOT moved here — it was deleted
//! with the subsystem (docs/PLUGIN_EXCISION.md §4).

/// Host version pin recorded on `plugin_grants.host_version` rows
/// (legacy schema kept for old-database compatibility; see migration 007).
pub const HOST_VERSION: &str = env!("CARGO_PKG_VERSION");

// ---------------------------------------------------------------------------
// Four-level risk grading (static, code-side)
// ---------------------------------------------------------------------------

/// Static risk grading for every known permission. The mapping lives in
/// code (never in manifests) — a package can never relabel its own
/// capabilities. Levels map 1:1 to the frontend presentation:
/// low = grey, medium = yellow, high = orange, critical = red + bold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskLevel {
    /// e.g. `storage` — "stores a small amount of local data".
    Low,
    /// e.g. `read:messages` — "can read your chat history".
    Medium,
    /// e.g. `send:messages` — "can send messages as you".
    High,
    /// e.g. `native:fs`, `native:lib` — arbitrary code / full takeover.
    Critical,
}

impl RiskLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            RiskLevel::Low => "low",
            RiskLevel::Medium => "medium",
            RiskLevel::High => "high",
            RiskLevel::Critical => "critical",
        }
    }
}

/// The permissions this host knows about, and therefore the only ones a
/// manifest may request (card 2). Everything else is rejected at parse time —
/// but any string that slips through elsewhere is still graded `Critical`.
///
/// Deliberately absent, for two different reasons:
///
///   * `ui:override` — existed only to hand the whole window to a package,
///     which the v2 platform does not offer at all.
///   * `render:custom_message`, `ui:chat-input-menu`, `native:fs`,
///     `native:lib` — names for capabilities the host does not implement yet.
///
/// `send:messages` came back with card 10: `ext::chat` now really does put a
/// view's text into one conversation, attributed and rate limited. Listing a
/// name that no code backs made manifests parse and then deliver nothing, which
/// is a lie in the only document an author reads. A permission returns to this
/// list only when the code behind it exists.
pub const KNOWN_PERMISSIONS: &[&str] = &[
    "storage",
    "read:messages",
    "access:network",
    "send:messages",
    // Card 21: one desktop notice. L1 because a notice carries no payload back
    // and writes nothing to disk; still a door, still the user's switch.
    "notify",
    // Card 23: files the user picked in a native dialog, one at a time. The
    // package never learns the path — it gets a handle the host can drop.
    "files:read:picked",
    // Card 24: writing to a destination the user names in a save dialog.
    "files:write:picked",
    // Card 25: folders the user hands over one by one. The permission opens the
    // question; the `extension_folders` row is the answer.
    "files:read:common",
    // Card 26: the same rows, upgraded to writable one at a time.
    "files:write:common",
    // Card 27: one conversation's text, newest thirty. The old `read:messages`
    // stays what it always said: new-message events, no history.
    "read:messages:text",
    // Card 28: the pictures already drawn in that conversation, thumbnails
    // only. Full-size bytes stay behind `files:read:picked`.
    "read:messages:media",
    // Card 29: the honest name for what `send:messages` has always done — one
    // attributed text line into the conversation on screen.
    "send:messages:text",
    // Card 30: reading the clipboard. The permission only makes the question
    // possible; a ticket the user minted is what makes one read happen.
    "clipboard:read",
    // Card 31: putting a picture the user picked into the conversation. The
    // bytes come from a handle, never from a path the package chose.
    "send:messages:media",
    // Card 22: the system clipboard. L2 — one paste, in the place the user
    // picked by pressing it. (It was filed under L3 while the ladder had no
    // other "one thing the user named" doors; the boundary never changed.)
    "clipboard:write",
    // Card 18: outbound HTTP, host by host. The door exists now, so the name
    // becomes declarable — a manifest may not ask for a permission no code backs.
    "http",
    // Card 32: the host's own log pane. L1 — a drawer, and one the user opens
    // to read it. Without the grant the lines are dropped, not queued.
    "log",
    // Card 33: the two places host chrome draws a package. Both are panels the
    // host already owns and the user already sees; the door decides whether the
    // package may fill them at all.
    "ui:sidebar",
    "ui:canvas",
    // Card 34: repainting the whole window from a manifest's two colours. L3 —
    // it is one package's idea, applied to every surface at once.
    "ui:theme",
    // Card 35: id-shaped commands the composer offers. L3 — a whole class of
    // input, not one message the user typed themselves.
    "commands",
    // Remote collaboration: pixels of the whole desktop, and injecting mouse /
    // keyboard input back into it. Both are L4 — the blast radius is the
    // machine itself — and both are always confirmed again per session.
    "screen:capture",
    "input:control",
];

/// Doors developer mode may take over on this machine.
///
/// A short, fixed list on purpose: only doors whose worst case stays inside
/// this machine and this account — its own drawer, a picked file, a panel the
/// host already draws, the clipboard write that lands where the user pressed.
/// Doors that speak as the user (`send:messages*`), reach the network
/// (`access:network`, `http`), read the chat history (`read:messages*`) or
/// read the clipboard (`clipboard:read`) are not here: developer mode lifts a
/// question, it never widens the blast radius. A name outside this list is
/// treated exactly as before even with the switch on.
pub const DEV_EDITABLE: &[&str] = &[
    "storage",
    "notify",
    "log",
    "ui:sidebar",
    "ui:canvas",
    "ui:theme",
    "commands",
    "files:read:picked",
    "files:write:picked",
    "clipboard:write",
];

/// Whether developer mode is allowed to take over this door locally.
pub fn dev_editable(perm: &str) -> bool {
    DEV_EDITABLE.contains(&perm)
}

/// Names the ladder defines but no code behind them exists, each with the
/// sentence an author gets instead of "unknown permission". These four are not
/// forgotten work with a date on it; three are refusals (see
/// `docs/EXTENSIONS_V2.md` §44). A name lands here rather than in
/// `KNOWN_PERMISSIONS` for one reason: no boundary can be drawn behind it, and
/// a permission without a boundary is a promise the host would be lying about.
pub const CLOSED_PERMISSIONS: &[(&str, &str)] = &[
    (
        "files:read:any",
        "any file on the disk is not a boundary this host can draw — ask for files:read:picked (the user picks) or files:read:common (the user hands over a folder)",
    ),
    (
        "files:write:any",
        "writing anywhere is not a boundary this host can draw — ask for files:write:picked (the user names the destination) or files:write:common (a folder handed over as writable)",
    ),
    (
        "read:messages:custom",
        "message types this host did not define can only be read once there is an envelope both sides understand; until then a package sees text and pictures",
    ),
    (
        "send:messages:custom",
        "sending a type only some peers can draw would put a half-rendered bubble in other people's chats — text and pictures are what the host can deliver to everyone",
    ),
];

/// Why a defined-but-closed permission stays closed, or `None` if the name is
/// open or unknown to the ladder at all.
pub fn closed_reason(perm: &str) -> Option<&'static str> {
    CLOSED_PERMISSIONS
        .iter()
        .find(|(name, _)| *name == perm)
        .map(|(_, why)| *why)
}

/// Static permission → risk grading. THE single source of truth (unknown
/// permission → worst case, fail closed).
pub fn risk_of(perm: &str) -> RiskLevel {
    match perm {
        "storage" => RiskLevel::Low,
        "notify" => RiskLevel::Low,
        "clipboard:write" => RiskLevel::Medium,
        "files:read:picked" => RiskLevel::Medium,
        "files:write:picked" => RiskLevel::Medium,
        "files:read:common" => RiskLevel::Medium,
        "files:write:common" => RiskLevel::Medium,
        "read:messages:text" => RiskLevel::Medium,
        "read:messages:media" => RiskLevel::Medium,
        "send:messages:text" => RiskLevel::High,
        "clipboard:read" => RiskLevel::High,
        "send:messages:media" => RiskLevel::High,
        "read:messages" => RiskLevel::Medium,
        "access:network" => RiskLevel::High,
        "send:messages" => RiskLevel::High,
        // Sending data out is the same kind of "outwards" as speaking as the
        // user: the allowlist limits *where*, not *what* leaves.
        "http" => RiskLevel::High,
        "log" => RiskLevel::Low,
        "ui:sidebar" => RiskLevel::Low,
        "ui:canvas" => RiskLevel::Low,
        "ui:theme" => RiskLevel::Medium,
        "commands" => RiskLevel::Medium,
        // Seeing the whole screen is high; typing into other programs is the
        // worst thing a package can do on this machine.
        "screen:capture" => RiskLevel::High,
        "input:control" => RiskLevel::Critical,
        _ => RiskLevel::Critical, // unknown → worst case, fail closed
    }
}

// ---------------------------------------------------------------------------
// Permission layering (card 11)
// ---------------------------------------------------------------------------
//
// Two questions are kept apart on purpose:
//
//   * risk (low/medium/high/critical) — how bad is the worst case if this is
//     granted? That is a label the user reads.
//   * layer (L1–L4) — how far can this reach, and therefore what does a fresh
//     install start as? That is a policy the host enforces.
//
// The ladder is a radius, not an action list: a permission's content (files,
// messages, the clipboard) says nothing about which rung it belongs on. `files`
// therefore shows up on three rungs — picked / a whole category / anywhere —
// because the same interface reaches vastly different distances. The four live
// permissions sit on L1, L3 and L4; the rest are defined here so the ladder is
// complete, but they are not declarable until the door behind them exists
// (`KNOWN_PERMISSIONS` is the list of what actually works).
//
// Defaults, one per rung, so the same permission is never auto-granted on one
// machine and silently blocked on another:
//
//   L1 allow — it can only touch its own drawer; refusing would break it
//   L2 ask   — the user points at one thing; pointing is the answer
//   L3 ask   — a whole category of their data; they answer once
//   L4 deny  — anywhere, or outwards into the world; must be switched on by hand
//
// `ask` and `deny` both block at runtime (there are no prompts). The difference
// is what the UI says: "still waiting for you" versus "already off".

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    /// Its own drawer: `storage`, and `notify` (a notice only goes out).
    L1,
    /// One thing the user named: a picked file or folder, a clipboard write
    /// that spills into other programs.
    L2,
    /// A whole category: the common directories, all conversation history.
    L3,
    /// Anywhere, or outwards: any path, the clipboard's contents, speaking as
    /// the user, the network.
    L4,
}

impl Layer {
    pub fn as_str(self) -> &'static str {
        match self {
            Layer::L1 => "l1",
            Layer::L2 => "l2",
            Layer::L3 => "l3",
            Layer::L4 => "l4",
        }
    }

    /// The state a fresh install starts in — host policy, not the package's.
    pub fn default_state(self) -> PermissionState {
        match self {
            Layer::L1 => PermissionState::Allow,
            Layer::L2 | Layer::L3 => PermissionState::Ask,
            Layer::L4 => PermissionState::Deny,
        }
    }
}

/// Every permission name the ladder knows about, live or not yet built.
///
/// This is deliberately a superset of [`KNOWN_PERMISSIONS`]: the ladder must be
/// able to place a door before the door is built (otherwise opening it later
/// means editing the policy). Declarability is a separate question, answered by
/// `KNOWN_PERMISSIONS`.
pub const DEFINED_PERMISSIONS: &[(&str, Layer)] = &[
    // L1 — its own drawer.
    ("storage", Layer::L1),
    ("notify", Layer::L1),
    // Card 32: its own log pane. A drawer the host keeps for it.
    ("log", Layer::L1),
    // Cards 33: the two panels host chrome already owns. The package fills a
    // place the user is already looking at — it does not reach past it.
    ("ui:sidebar", Layer::L1),
    ("ui:canvas", Layer::L1),
    // L2 — what the user pointed at.
    ("files:read:picked", Layer::L2),
    ("files:write:picked", Layer::L2),
    // Writing the clipboard is one paste, in the place the user pressed. It
    // shares L2's "you named this one" radius; reading it stays L4 below.
    ("clipboard:write", Layer::L2),
    // L3 — a whole category.
    ("files:read:common", Layer::L3),
    ("files:write:common", Layer::L3),
    ("read:messages", Layer::L3), // legacy name for :text
    ("read:messages:text", Layer::L3),
    ("read:messages:media", Layer::L3),
    ("read:messages:custom", Layer::L3),
    // Card 34: every surface at once, from two colours the manifest chose.
    ("ui:theme", Layer::L3),
    // Card 35: a class of composer input, not one message.
    ("commands", Layer::L3),
    // L4 — anywhere, or outwards.
    ("files:read:any", Layer::L4),
    ("files:write:any", Layer::L4),
    ("clipboard:read", Layer::L4),
    ("send:messages", Layer::L4), // legacy name for :text
    ("send:messages:text", Layer::L4),
    ("send:messages:media", Layer::L4),
    ("send:messages:custom", Layer::L4),
    ("access:network", Layer::L4),
    ("http", Layer::L4),
    ("screen:capture", Layer::L4),
    ("input:control", Layer::L4),
];

/// Rung of a defined permission. `None` for a name the ladder has never heard
/// of — callers must fail closed rather than invent a layer.
pub fn layer_of(perm: &str) -> Option<Layer> {
    DEFINED_PERMISSIONS
        .iter()
        .find(|(name, _)| *name == perm)
        .map(|(_, layer)| *layer)
}

/// State a fresh grant of `perm` starts in (unknown → deny, fail closed).
///
/// Behaviour doors follow their layer (L1 allow, L2/L3 ask, L4 deny) because an
/// `ask` there has a moment to happen at. Host-chrome doors have no such
/// moment, so a fresh grant above L1 starts at `deny`: the panel, the palette
/// or the commands are simply not there until the user opens that door by hand.
pub fn default_state(perm: &str) -> PermissionState {
    match layer_of(perm) {
        Some(Layer::L1) => PermissionState::Allow,
        Some(_) if !asks_every_time(perm) => PermissionState::Deny,
        Some(layer) => layer.default_state(),
        None => PermissionState::Deny,
    }
}

/// One row of the host's catalogue, for the settings card.
///
/// The card used to print only the rows a package declared, so a package that
/// asked for four doors made the whole ladder look like four doors. The
/// catalogue is the host's own list, sent alongside: a package's asks are
/// switches, everything else is a fact the user can read ("the host has this
/// one too, this package did not ask for it").
#[derive(Debug, Clone, serde::Serialize)]
pub struct CatalogRow {
    pub name: &'static str,
    pub layer: &'static str,
    pub risk: &'static str,
    /// Whether this door can be held at "ask before every call".
    ///
    /// Behaviour doors can; host-chrome doors cannot, and the card needs to
    /// know which is which so it only offers green/red where red and green are
    /// the only two answers that mean anything (`asks_every_time`).
    pub each_time: bool,
}

/// Does an `ask` on this door mean "ask before every call"?
///
/// Behaviour doors act on something outside the package — a file, the
/// clipboard, a message, the network — so the question can be asked at the
/// moment of the act and answered "yes, this once". Doors that build host
/// chrome (`ui:sidebar`, `ui:canvas`, `ui:theme`, `commands`) have no single
/// act to ask about: a panel either exists or it does not, so an `ask` there
/// stays a question the card settles before the door opens.
pub fn asks_every_time(perm: &str) -> bool {
    matches!(
        perm,
        "storage"
            | "notify"
            | "files:read:picked"
            | "files:write:picked"
            | "files:read:common"
            | "files:write:common"
            | "clipboard:write"
            | "clipboard:read"
            | "read:messages"
            | "read:messages:text"
            | "read:messages:media"
            | "read:messages:custom"
            | "send:messages"
            | "send:messages:text"
            | "send:messages:media"
            | "send:messages:custom"
            | "access:network"
            | "http"
            | "screen:capture"
            | "input:control"
    )
}

/// Every door the host can actually open, in ladder order (L1 → L4).
pub fn catalog() -> Vec<CatalogRow> {
    let mut out = Vec::new();
    for layer in [Layer::L1, Layer::L2, Layer::L3, Layer::L4] {
        for name in KNOWN_PERMISSIONS.iter() {
            if layer_of(name) != Some(layer) {
                continue;
            }
            out.push(CatalogRow {
                name,
                layer: layer.as_str(),
                risk: risk_of(name).as_str(),
                each_time: asks_every_time(name),
            });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Three-state permission model
// ---------------------------------------------------------------------------

/// Runtime state of a single permission, persisted in
/// `plugin_grants.state` (legacy schema, kept for old-database compatibility).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionState {
    Allow,
    Ask,
    Deny,
    /// On, but only inside the circle the user drew: `http` to the hosts they
    /// ticked, `send:messages*` to the people they ticked. Outside the circle
    /// is a refusal, not a warning — a warning would be the permission being on.
    Restricted,
}

impl PermissionState {
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionState::Allow => "allow",
            PermissionState::Ask => "ask",
            PermissionState::Deny => "deny",
            PermissionState::Restricted => "restricted",
        }
    }

    /// `None` for garbage strings — callers must fail closed on those.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "allow" => Some(PermissionState::Allow),
            "ask" => Some(PermissionState::Ask),
            "deny" => Some(PermissionState::Deny),
            "restricted" => Some(PermissionState::Restricted),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Restriction scope
// ---------------------------------------------------------------------------

/// What a `restricted` grant is held inside: the unit the user circles.
///
/// Two doors have a natural unit, and only these two:
///
///   * `http` — a host. The user ticks a subset of the hosts the manifest
///     already declared, so restricting can only ever narrow, never widen.
///   * `send:messages*` — a conversation: one peer's id, or one group's topic.
///
/// Everything else either has its own circle already (`files:*` goes through
/// `extension_folders`, one folder at a time) or has no unit to circle at all
/// (host chrome: a panel exists or it does not). A permission without a unit
/// cannot be restricted, and asking for it is refused rather than accepted and
/// silently ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    Host,
    Peer,
}

/// Which unit holds `perm`'s circle, or `None` when this door cannot be
/// restricted at all.
pub fn scope_kind(perm: &str) -> Option<ScopeKind> {
    match perm {
        "http" => Some(ScopeKind::Host),
        "send:messages" | "send:messages:text" | "send:messages:media" => Some(ScopeKind::Peer),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risk_grading_is_static_and_fail_closed() {
        assert_eq!(risk_of("storage"), RiskLevel::Low);
        assert_eq!(risk_of("read:messages"), RiskLevel::Medium);
        assert_eq!(risk_of("access:network"), RiskLevel::High);
        // A permission the host removed stays Critical if a stale row carries
        // it: unknown strings never grade lower than their history.
        assert_eq!(risk_of("native:fs"), RiskLevel::Critical);
        assert_eq!(risk_of("totally-unknown"), RiskLevel::Critical);
    }

    #[test]
    fn every_defined_name_is_either_open_or_explained() {
        // A name may not quietly vanish from the ladder: it is open, or it is
        // closed with a sentence an author can act on. Nothing in between.
        for (name, _) in DEFINED_PERMISSIONS {
            let open = KNOWN_PERMISSIONS.contains(name);
            let explained = closed_reason(name).is_some();
            assert!(
                open ^ explained,
                "`{name}` is either open and explained, or closed and explained — not both, not neither"
            );
        }
        for (name, why) in CLOSED_PERMISSIONS {
            assert!(layer_of(name).is_some(), "`{name}` is closed but not on the ladder");
            assert!(!KNOWN_PERMISSIONS.contains(name), "`{name}` cannot be closed and declarable");
            assert!(!why.trim().is_empty(), "`{name}` is closed without a reason");
        }
    }

    #[test]
    fn the_catalogue_shows_every_askable_door_once_in_ladder_order() {
        // Card 36: the card promises "this is the whole ladder". So the
        // catalogue must be exactly the askable doors — no more (a name the
        // host cannot grant would be a switch that lies) and no fewer (the
        // user counted 21 doors across four rungs and expects to see them).
        let rows = catalog();
        assert_eq!(rows.len(), KNOWN_PERMISSIONS.len());
        let mut names: Vec<&str> = rows.iter().map(|r| r.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), rows.len(), "a door is listed twice");

        let rung = |l: &str| ["l1", "l2", "l3", "l4"].iter().position(|x| *x == l);
        let mut seen = 0;
        for r in &rows {
            let here = rung(r.layer).expect("catalogue row with an unknown layer");
            assert!(here >= seen, "{} sits below {}", r.name, r.layer);
            seen = here;
        }
        // Four rungs, and every rung has something a package can ask for —
        // otherwise "L2/L3 is unusable" would be the host's own doing.
        for l in ["l1", "l2", "l3", "l4"] {
            assert!(
                rows.iter().any(|r| r.layer == l),
                "no door on {l}: the rung would be decorative"
            );
        }
    }

    #[test]
    fn the_known_list_holds_only_permissions_that_do_something() {
        // Ruling behind cards 7, 9 and 10: names for unimplemented capabilities
        // are not offered, and are put back only with the code behind them.
        for gone in [
            "ui:override",
            "render:custom_message",
            "ui:chat-input-menu",
            "native:fs",
            "native:lib",
        ] {
            assert!(
                !KNOWN_PERMISSIONS.contains(&gone),
                "`{gone}` is not implemented and must not appear in the manifest whitelist"
            );
        }
        // `send:messages` is implemented (ext::chat) and therefore offered.
        assert!(KNOWN_PERMISSIONS.contains(&"send:messages"));
        // Card 18: `http` joined the live list when the proxy landed.
        assert!(KNOWN_PERMISSIONS.contains(&"http"));
        assert_eq!(risk_of("http"), RiskLevel::High);
        // Card 21: `notify` joined it when the notice door opened.
        assert!(KNOWN_PERMISSIONS.contains(&"notify"));
        assert_eq!(risk_of("notify"), RiskLevel::Low);
        // Card 22: `clipboard:write` joined it when the clipboard door opened.
        assert!(KNOWN_PERMISSIONS.contains(&"clipboard:write"));
        assert_eq!(risk_of("clipboard:write"), RiskLevel::Medium);
        // Card 23: so did `files:read:picked`.
        assert!(KNOWN_PERMISSIONS.contains(&"files:read:picked"));
        assert_eq!(risk_of("files:read:picked"), RiskLevel::Medium);
        // Card 24: and the write side.
        assert!(KNOWN_PERMISSIONS.contains(&"files:write:picked"));
        assert_eq!(risk_of("files:write:picked"), RiskLevel::Medium);
        // Card 25: a whole folder, one the user handed over.
        assert!(KNOWN_PERMISSIONS.contains(&"files:read:common"));
        assert_eq!(risk_of("files:read:common"), RiskLevel::Medium);
        // Card 26: and the writable half of the same rows.
        assert!(KNOWN_PERMISSIONS.contains(&"files:write:common"));
        assert_eq!(risk_of("files:write:common"), RiskLevel::Medium);
        // Card 27: history reads, one conversation at a time.
        assert!(KNOWN_PERMISSIONS.contains(&"read:messages:text"));
        assert_eq!(risk_of("read:messages:text"), RiskLevel::Medium);
        // Card 28: thumbnails of what the chat already showed.
        assert!(KNOWN_PERMISSIONS.contains(&"read:messages:media"));
        assert_eq!(risk_of("read:messages:media"), RiskLevel::Medium);
        // Card 29: the narrow name for sending text.
        assert!(KNOWN_PERMISSIONS.contains(&"send:messages:text"));
        assert_eq!(risk_of("send:messages:text"), RiskLevel::High);
        // Card 30: clipboard reads, one ticket at a time.
        assert!(KNOWN_PERMISSIONS.contains(&"clipboard:read"));
        assert_eq!(risk_of("clipboard:read"), RiskLevel::High);
        // Card 31: pictures into the chat, from a picked handle only.
        assert!(KNOWN_PERMISSIONS.contains(&"send:messages:media"));
        assert_eq!(risk_of("send:messages:media"), RiskLevel::High);
        // Cards 32–35: host chrome, each with code behind the name.
        for (perm, risk) in [
            ("log", RiskLevel::Low),
            ("ui:sidebar", RiskLevel::Low),
            ("ui:canvas", RiskLevel::Low),
            ("ui:theme", RiskLevel::Medium),
            ("commands", RiskLevel::Medium),
        ] {
            assert!(KNOWN_PERMISSIONS.contains(&perm), "`{perm}` is not declareable");
            assert_eq!(risk_of(perm), risk);
        }
        // Remote collaboration: the whole screen out, and keyboard/mouse back in.
        assert!(KNOWN_PERMISSIONS.contains(&"screen:capture"));
        assert_eq!(risk_of("screen:capture"), RiskLevel::High);
        assert_eq!(layer_of("screen:capture"), Some(Layer::L4));
        assert_eq!(default_state("screen:capture"), PermissionState::Deny);
        assert!(asks_every_time("screen:capture"));
        assert!(KNOWN_PERMISSIONS.contains(&"input:control"));
        assert_eq!(risk_of("input:control"), RiskLevel::Critical);
        assert_eq!(layer_of("input:control"), Some(Layer::L4));
        assert_eq!(default_state("input:control"), PermissionState::Deny);
        assert!(asks_every_time("input:control"));
        assert_eq!(KNOWN_PERMISSIONS.len(), 23);
        assert_eq!(risk_of("send:messages"), RiskLevel::High);
    }

    #[test]
    fn permission_state_round_trip_and_garbage() {
        for s in ["allow", "ask", "deny"] {
            assert_eq!(PermissionState::parse(s).unwrap().as_str(), s);
        }
        assert!(PermissionState::parse("yes").is_none());
        assert!(PermissionState::parse("").is_none());
    }

    #[test]
    fn every_rung_has_doors_a_package_can_actually_ask_for() {
        // A rung with no live permission is a switch that cannot change
        // anything: the radius is only real when each step has somewhere to
        // land. L2 stays the thinnest — "one thing you pointed at" is a small
        // category by nature — so the floor is three, not "evenly spread".
        let mut live = 0;
        for (level, name) in [
            (Layer::L1, "l1"),
            (Layer::L2, "l2"),
            (Layer::L3, "l3"),
            (Layer::L4, "l4"),
        ] {
            let count = KNOWN_PERMISSIONS
                .iter()
                .filter(|p| layer_of(p) == Some(level))
                .count();
            live += count;
            assert!(
                count >= 3,
                "`{name}` offers only {count} live permissions — a rung nobody can stand on"
            );
        }
        // "At least fifteen real doors" is a product promise, not a vibe.
        assert!(live >= 20, "only {live} live permissions");
        // Old names and new ones must not drift into the same rung twice.
        assert_eq!(
            layer_of("read:messages"),
            layer_of("read:messages:text"),
            "the legacy alias must stay on the same rung as the name it aliases"
        );
        // Card 32–35 sit where their radius says.
        assert_eq!(layer_of("log"), Some(Layer::L1));
        assert_eq!(layer_of("ui:sidebar"), Some(Layer::L1));
        assert_eq!(layer_of("ui:canvas"), Some(Layer::L1));
        assert_eq!(layer_of("ui:theme"), Some(Layer::L3));
        assert_eq!(layer_of("commands"), Some(Layer::L3));
        assert_eq!(layer_of("clipboard:write"), Some(Layer::L2));
    }

    #[test]
    fn layers_carry_the_default_not_the_manifest() {
        // L1: usable out of the box, still revocable.
        assert_eq!(layer_of("storage"), Some(Layer::L1));
        assert_eq!(default_state("storage"), PermissionState::Allow);
        // L2 / L3: the user answers; enabling waits for it.
        assert_eq!(layer_of("files:read:picked"), Some(Layer::L2));
        assert_eq!(default_state("files:read:picked"), PermissionState::Ask);
        assert_eq!(layer_of("read:messages"), Some(Layer::L3));
        assert_eq!(default_state("read:messages"), PermissionState::Ask);
        // L4: anywhere, or outwards — off until switched on by hand.
        assert_eq!(layer_of("send:messages"), Some(Layer::L4));
        assert_eq!(default_state("send:messages"), PermissionState::Deny);
        assert_eq!(layer_of("access:network"), Some(Layer::L4));
        assert_eq!(default_state("access:network"), PermissionState::Deny);
        assert_eq!(layer_of("files:write:any"), Some(Layer::L4));
        assert_eq!(default_state("http"), PermissionState::Deny);
        // Anything the ladder never heard of has no layer and no grant.
        assert_eq!(layer_of("native:fs"), None);
        assert_eq!(default_state("native:fs"), PermissionState::Deny);

        // The message split: the same door at three scopes, all L3/L4.
        assert_eq!(layer_of("read:messages:media"), Some(Layer::L3));
        assert_eq!(layer_of("send:messages:custom"), Some(Layer::L4));
        assert_eq!(default_state("send:messages:media"), PermissionState::Deny);
    }

    #[test]
    fn the_ladder_is_complete_and_only_its_own_rungs_lead() {
        // The whole table must be usable by `layer_of`, and the table is the
        // only place a rung may come from.
        for (name, layer) in DEFINED_PERMISSIONS {
            assert_eq!(layer_of(name), Some(*layer), "`{name}` is missing from the ladder");
            // Behaviour doors take their rung's default. Host-chrome doors have
            // no moment to ask at, so above L1 they start closed instead of
            // pretending to be a pending question.
            let expected = if *layer == Layer::L1 || asks_every_time(name) {
                layer.default_state()
            } else {
                PermissionState::Deny
            };
            assert_eq!(default_state(name), expected, "`{name}` disagrees with its own rung");
        }
        // Four rungs, increasing radius, nothing below L1 or above L4.
        assert_eq!(
            [Layer::L1, Layer::L2, Layer::L3, Layer::L4].map(|l| l.as_str()),
            ["l1", "l2", "l3", "l4"]
        );
        assert!(
            Layer::L1 < Layer::L2 && Layer::L2 < Layer::L3 && Layer::L3 < Layer::L4,
            "the ladder must be ordered by radius"
        );
        // Only L1 is granted without the user; nothing else starts allowed.
        for (name, layer) in DEFINED_PERMISSIONS {
            if *layer != Layer::L1 {
                assert_ne!(
                    default_state(name),
                    PermissionState::Allow,
                    "`{name}` is on {} and must never be granted without the user",
                    layer.as_str()
                );
            }
        }
        // Everything the host offers must be nailed to a rung, and offering
        // something nobody has placed would be a policy hole.
        for perm in KNOWN_PERMISSIONS {
            let layer = layer_of(perm).unwrap_or_else(|| panic!("`{perm}` has no rung"));
            // Critical is the worst grade and is normally how an unknown name
            // fails closed. A door the host actually offers may carry it only
            // on the outermost rung AND only when every use is re-confirmed by
            // the host (today: `input:control`, full keyboard/mouse takeover).
            if risk_of(perm) == RiskLevel::Critical {
                assert_eq!(
                    layer,
                    Layer::L4,
                    "`{perm}` is offered as Critical but is not on L4"
                );
                assert!(
                    asks_every_time(perm),
                    "`{perm}` is offered as Critical but does not ask every time"
                );
            }
            // Risk grades how bad, the rung grades how far — two axes, so not a
            // bijection. The rule is one-way: a wider door is never graded
            // lower than a narrower one. Medium therefore spans L2 (one thing
            // the user pointed at) and L3 (a whole category).
            let floor = match layer {
                Layer::L1 => RiskLevel::Low,
                Layer::L2 | Layer::L3 => RiskLevel::Medium,
                Layer::L4 => RiskLevel::High,
            };
            assert!(
                risk_of(perm) >= floor,
                "`{perm}` is on {} but only graded {:?}",
                layer.as_str(),
                risk_of(perm)
            );
        }
    }

    #[test]
    fn every_defined_door_that_is_not_built_stays_undeclarable() {
        // Defined ≠ declareable: a manifest may only name what the code backs.
        let unimplemented = [
            // `notify` left this list in card 21: ext::notify now raises one.
            // `files:read:picked` left in card 23, `files:write:picked` in 24,
            // `files:read:common` in 25, `files:write:common` in 26,
            // `read:messages:text` in 27, `read:messages:media` in 28,
            // `send:messages:text` in 29, `clipboard:read` in 30,
            // `send:messages:media` in 31.
            // `clipboard:write` left it in card 22.
            "read:messages:custom",
            "files:read:any",
            "files:write:any",
            "send:messages:custom",
        ];
        for perm in unimplemented {
            assert!(
                layer_of(perm).is_some(),
                "`{perm}` has a rung even though it is not built yet"
            );
            assert!(
                !KNOWN_PERMISSIONS.contains(&perm),
                "`{perm}` is not built and must not be declarable"
            );
        }
        // The ladder is exactly "live + not built": adding a name to the table
        // without a home for it on either side is the way policy drifts.
        assert_eq!(
            DEFINED_PERMISSIONS.len(),
            KNOWN_PERMISSIONS.len() + unimplemented.len()
        );
        // Every live permission is in the table exactly once.
        for perm in KNOWN_PERMISSIONS {
            assert_eq!(
                DEFINED_PERMISSIONS.iter().filter(|(n, _)| n == perm).count(),
                1,
                "`{perm}` appears once and only once on the ladder"
            );
        }
    }
}
