#!/usr/bin/env python3
"""Resolve main.rs (5 blocks) + live_tests.rs (1 block) + account.rs field
additions."""
import sys

# ---------------- main.rs ---------------------------------------------------
P = "/home/z/my-project/mwt/src-tauri/src/main.rs"
src = open(P).read()

def rep(old, new):
    global src
    if old not in src:
      sys.exit(f"main.rs pattern not found:\n{old[:150]}")
    src = src.replace(old, new)

# struct: drop master's AtomicU8 field (mine's Mutex<String> comes via block 78)
rep("""    /// Real transport connectivity (see `network::NetworkStatus`), updated by
    /// the network loop's monitor.
    pub network_status: AtomicU8,
""", "")

# block 78: keep BOTH sides (privacy_mode_active + net_status + telemetry)
rep("""<<<<<<< cb78aae
    /// Privacy-mode setting captured when the endpoint is bound. Messaging
    /// uses this snapshot so its delivery policy matches the active relay mode
    /// (the setting only takes effect after a restart).
    pub privacy_mode_active: AtomicBool,
=======
    /// Real network status (P2-2): "connecting" | "online" | "offline" as
    /// decided by the network loop's endpoint watcher. Written there, read by
    /// the `get_net_status` command (GUI catch-up) and mirrored to the
    /// frontend via the `net-status` event.
    pub net_status: Mutex<String>,
    /// Dev-mode message telemetry (bounded FIFO cache, see `telemetry`).
    pub telemetry: telemetry::TelemetryCache,
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""    /// Privacy-mode setting captured when the endpoint is bound. Messaging
    /// uses this snapshot so its delivery policy matches the active relay mode
    /// (the setting only takes effect after a restart).
    pub privacy_mode_active: AtomicBool,
    /// Real network status (P2-2): "connecting" | "online" | "offline" as
    /// decided by the network loop's endpoint watcher. Written there, read by
    /// the `get_net_status` command (GUI catch-up) and mirrored to the
    /// frontend via the `net-status` event.
    pub net_status: Mutex<String>,
    /// Dev-mode message telemetry (bounded FIFO cache, see `telemetry`).
    pub telemetry: telemetry::TelemetryCache,""")

# methods: drop NetworkStatus-typed getters/setters, keep a string-model
# is_network_online (messaging's strict-delivery checks use it)
rep("""    pub fn network_status(&self) -> network::NetworkStatus {
        network::NetworkStatus::from_u8(self.network_status.load(Ordering::Relaxed))
    }

    /// Store the latest connectivity state. Returns true when it changed, so
    /// callers only emit one UI event per transition.
    pub fn set_network_status(&self, status: network::NetworkStatus) -> bool {
        let previous = self.network_status.swap(status.as_u8(), Ordering::Relaxed);
        previous != status.as_u8()
    }

    pub fn is_network_online(&self) -> bool {
        self.network_status() == network::NetworkStatus::Online
    }""",
"""    /// Whether the watcher currently considers the transport reachable
    /// (string model: the lamp is green).
    pub fn is_network_online(&self) -> bool {
      self.net_status
          .lock()
          .map(|s| s.as_str() == "online")
          .unwrap_or(false)
    }""")

# block 635: ext-host dispatch first, then master's WebView2 check
rep("""<<<<<<< cb78aae
    // A missing WebView2 runtime makes Tauri abort window creation. Check it
    // up front so the user gets an actionable native dialog.
    check_webview2()?;
=======
    // L4 native-library host mode: `main --cc-ext-host <ext-id> <lib>...`.
    // The executable re-spawns ITSELF as a sandboxed child; the native libs
    // of a privileged extension never load into the GUI process. See
    // plugins/ext_host.rs for the wire protocol.
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if let Some(pos) = argv.iter().position(|a| a == "--cc-ext-host") {
        std::process::exit(plugins::ext_host::run_host(argv[pos + 1..].to_vec()));
    }
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""      // L4 native-library host mode: `main --cc-ext-host <ext-id> <lib>...`.
    // The executable re-spawns ITSELF as a sandboxed child; the native libs
    // of a privileged extension never load into the GUI process. See
    // plugins/ext_host.rs for the wire protocol.
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if let Some(pos) = argv.iter().position(|a| a == "--cc-ext-host") {
        std::process::exit(plugins::ext_host::run_host(argv[pos + 1..].to_vec()));
    }

    // A missing WebView2 runtime makes Tauri abort window creation. Check it
    // up front so the user gets an actionable native dialog.
    check_webview2()?;""")

open(P, "w").write(src)
print("main.rs stage 1 ok")

# blocks 685 / 908 / 962 need full-side processing -> line-based
lines = src.split("\n")

def find_blocks():
    out, n = [], 0
    while n < len(lines):
      if lines[n].startswith("<<<<<<<"):
          m = n + 1
          while not lines[m].startswith("======="):
              m += 1
          q = m + 1
          while not lines[q].startswith(">>>>>>>"):
              q += 1
          out.append((n, m, q))
          n = q + 1
      else:
          n += 1
    return out

blocks = find_blocks()
assert len(blocks) == 3, [b[0]+1 for b in blocks]

# block 685: mine (build_account_state / AccountManager)
i, m, q = blocks[0]
assert "build_account_state" in lines[m+1] or "build_account_state" in "\n".join(lines[m+1:q]), lines[m+1]
lines[i:q+1] = lines[m+1:q]

# block 908: merged registration (mine's + master's retry/abort)
blocks = find_blocks()
i, m, q = blocks[0]
ours = lines[i+1:m]
theirs = lines[m+1:q]
merged = list(theirs)
for name in ("commands::retry_file_transfer", "commands::abort_file_transfer"):
    if any(name in l for l in ours) and not any(name in l for l in merged):
      # insert right after send_group_file line for stable ordering
      idx = next(n for n, l in enumerate(merged) if "send_group_file" in l)
      merged.insert(idx + 1, f"              {name},")
lines[i:q+1] = merged

# block 962: master shape + graceful shutdown + mine's session_end_clean
blocks = find_blocks()
i, m, q = blocks[0]
RUN = '''        .expect("error while building tauri application");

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
          // Mark the session CLEAN only on a requested exit — a crash,
          // kill or power loss leaves the flag down, which the next
          // startup converts into an abnormal-exit strike (2 strikes →
          // safe mode).
          plugins::privileged::session_end_clean();
      }
      tauri::RunEvent::Exit => {
          plugins::privileged::session_end_clean();
      }
      _ => {}
    });'''.split("\n")
lines[i:q+1] = RUN

src = "\n".join(lines)
# import cleanup: AtomicU8 no longer used
src = src.replace(
    "use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};",
    "use std::sync::atomic::{AtomicBool, Ordering};")
open(P, "w").write(src)
bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("main.rs markers left:", len(bad))
for probe in ["privacy_mode_active", "net_status: Mutex<String>", "is_network_online",
            "is_privacy_mode", "shutting_down", "check_webview2", "--cc-ext-host",
            "session_end_clean", "retry_file_transfer", "abort_file_transfer",
            "build_account_state"]:
    print(probe, ":", src.count(probe))
for gone in ["AtomicU8", "NetworkStatus", "set_network_status", "get_transfers",
           "get_network_status"]:
    print(gone, "left:", src.count(gone))

# ---------------- live_tests.rs ----------------------------------------------
P = "/home/z/my-project/mwt/src-tauri/src/live_tests.rs"
src = open(P).read()
src = src.replace("""        network_status: std::sync::atomic::AtomicU8::new(
            crate::network::NetworkStatus::Offline.as_u8(),
        ),
        shutting_down: AtomicBool::new(false),
""", """        shutting_down: AtomicBool::new(false),
""")
src = src.replace("""<<<<<<< cb78aae
        privacy_mode_active: AtomicBool::new(false),
=======
        net_status: Mutex::new("connecting".to_string()),
        telemetry: crate::telemetry::TelemetryCache::default(),
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""        privacy_mode_active: AtomicBool::new(false),
        net_status: Mutex::new("connecting".to_string()),
        telemetry: crate::telemetry::TelemetryCache::default(),""")
open(P, "w").write(src)
bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("\nlive_tests.rs markers left:", len(bad))
print("AtomicU8 left:", src.count("AtomicU8"), "| NetworkStatus left:", src.count("NetworkStatus"))

# ---------------- account.rs: new AppState fields ----------------------------
P = "/home/z/my-project/mwt/src-tauri/src/account.rs"
src = open(P).read()
old = """        logged_in: std::sync::atomic::AtomicBool::new(false),
        relay_active: std::sync::atomic::AtomicBool::new(false),
        relay_fallback_notice: std::sync::Mutex::new(None),
        net_status: std::sync::Mutex::new("connecting".to_string()),
        telemetry: Default::default(),
    });"""
new = """        logged_in: std::sync::atomic::AtomicBool::new(false),
        relay_active: std::sync::atomic::AtomicBool::new(false),
        // Set just before the network loop tears the endpoint down, so
        // background monitors stop touching it.
        shutting_down: std::sync::atomic::AtomicBool::new(false),
        relay_fallback_notice: std::sync::Mutex::new(None),
        // Privacy-mode snapshot: the relay mode is bound when the endpoint
        // starts, so a runtime toggle only applies after a restart.
        privacy_mode_active: std::sync::atomic::AtomicBool::new(
            crate::user::get_setting(&database, "privacy_mode").as_deref() == Some("1"),
        ),
        net_status: std::sync::Mutex::new("connecting".to_string()),
        telemetry: Default::default(),
    });"""
if old not in src:
    sys.exit("account.rs pattern not found")
src = src.replace(old, new)
open(P, "w").write(src)
print("account.rs: privacy_mode_active:", src.count("privacy_mode_active"),
    "| shutting_down:", src.count("shutting_down"))
