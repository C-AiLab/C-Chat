#!/usr/bin/env python3
"""C1 acceptance check: every constant/anchor cited in docs/plugin-dev/
vs the actual source. Prints PASS/FAIL per claim."""
import re, subprocess, sys

R = "/home/z/my-project/c-chat"
def rd(p):
    return open(f"{R}/{p}", encoding="utf-8").read()

def line_of(path, needle):
    lines = rd(path).splitlines()
    for i, l in enumerate(lines, 1):
        if needle in l:
            return i
    return None

checks = []
def ck(name, ok):
    checks.append((name, ok))

# --- WIT signatures in docs match wit/plugin.wit exactly ---------------
wit = rd("src-tauri/wit/plugin.wit")
for sig in [
    "storage-get: func(key: string) -> result<option<string>, string>;",
    "storage-set: func(key: string, value: string) -> result<_, string>;",
    "send-message: func(chat-id: string, chat-type: string, payload: string) -> result<string, string>;",
    "export on-load: func(ctx: string) -> result<_, string>;",
    "export handle-event: func(event: string) -> result<option<string>, string>;",
    "export on-action: func(action: string) -> result<option<string>, string>;",
    "package cc:plugin@1.0.0;",
    "import host;",
]:
    ck(f"WIT: {sig[:40]}…", sig in wit)
for f in ["docs/plugin-dev/01-quickstart.md", "docs/plugin-dev/04-host-api.md"]:
    body = rd(f)
    for sig in [
        "storage-get: func(key: string) -> result<option<string>, string>;",
        "send-message: func(chat-id: string, chat-type: string, payload: string) -> result<string, string>;",
    ]:
        if f.endswith("01-quickstart.md") or sig.startswith("send"):
            ck(f"{f.split('/')[-1]} contains {sig[:30]}…", sig in body)

# --- constants ---------------------------------------------------------
def const(path, needle, want, label):
    m = re.search(re.escape(needle) + r"(.+?);", rd(path))
    got = str(eval(m.group(1).rstrip(")"))) if m else None
    ck(f"const {label} = {want}", got == str(want))

const("src-tauri/src/plugins/mod.rs", "const MAX_ZIP_ENTRIES: usize =", 256, "zip entries")
const("src-tauri/src/plugins/mod.rs", "const MAX_PACKAGE_TOTAL: u64 =", 20*1024*1024, "pkg total")
const("src-tauri/src/plugins/mod.rs", "const MAX_PLUGIN_JSON: u64 =", 64*1024, "plugin.json")
const("src-tauri/src/plugins/mod.rs", "const MAX_ENTRY_FILE: u64 =", 16*1024*1024, "entry wasm")
const("src-tauri/src/plugins/mod.rs", "const MAX_CONSECUTIVE_FAULTS: u32 =", 3, "faults→quarantine")
const("src-tauri/src/plugins/mod.rs", "const ACTION_REPLY_TIMEOUT: Duration = Duration::from_secs(", 15, "action timeout")
const("src-tauri/src/plugins/mod.rs", "const INBOX_CAPACITY: usize =", 256, "inbox")
const("src-tauri/src/plugins/runtime.rs", "pub const FUEL_PER_CALL: u64 =", 5_000_000, "fuel")
const("src-tauri/src/plugins/runtime.rs", "pub const EPOCH_TICK_MS: u64 =", 250, "epoch tick")
const("src-tauri/src/plugins/runtime.rs", "pub const EPOCH_DEADLINE_TICKS: u64 =", 4, "epoch ticks")
const("src-tauri/src/plugins/host_api.rs", "const PAYLOAD_MAX: usize =", 64*1024, "payload")
const("src-tauri/src/plugins/host_api.rs", "pub const EVENT_CONTENT_MAX: usize =", 16*1024, "event content")
const("src-tauri/src/plugins/host_api.rs", "pub const ASK_TIMEOUT: Duration = Duration::from_secs(", 30, "ask timeout")
const("src-tauri/src/plugins/host_api.rs", "pub const ASK_THROTTLE: Duration = Duration::from_secs(", 1, "ask throttle")
const("src-tauri/src/plugins/storage.rs", "pub const KEY_MAX: usize =", 128, "kv key")
const("src-tauri/src/plugins/storage.rs", "pub const VALUE_MAX: usize =", 32*1024, "kv value")
const("src-tauri/src/plugins/manifest.rs", "pub const DEFAULT_QUOTA_KB: u32 =", 512, "quota default")
const("src-tauri/src/plugins/manifest.rs", "pub const MAX_QUOTA_KB: u32 =", 2048, "quota max")
const("src-tauri/src/plugins/manifest.rs", "pub const MAX_MESSAGE_TYPES: usize =", 8, "msg types")
const("src-tauri/src/plugins/privileged.rs", "const MAX_EXT_ENTRIES: usize =", 4096, "ext entries")
const("src-tauri/src/plugins/privileged.rs", "const MAX_EXT_TOTAL: u64 =", 200*1024*1024, "ext total")
const("src-tauri/src/plugins/privileged.rs", "const MAX_EXT_FILE: u64 =", 64*1024*1024, "ext file")
const("src-tauri/src/plugins/privileged.rs", "const TICKET_TTL: Duration = Duration::from_secs(", 5*60, "ticket ttl")
const("src-tauri/src/plugins/privileged.rs", "const PW_MAX_ATTEMPTS: u32 =", 10, "pw attempts")
const("src-tauri/src/plugins/privileged.rs", "const PW_WINDOW: Duration = Duration::from_secs(", 10, "pw window")
const("src-tauri/src/plugins/privileged.rs", "const PW_LOCKOUT: Duration = Duration::from_secs(", 60, "pw lockout")
const("src-tauri/src/plugins/privileged.rs", "const CHILD_HANDSHAKE: Duration = Duration::from_secs(", 10, "handshake")
const("src-tauri/src/plugins/privileged.rs", "const ABNORMAL_EXITS_TO_SAFE_MODE: u32 =", 2, "abnormal exits")
const("src-tauri/src/plugins/bridge.rs", "const BRIDGE_BODY_MAX: usize =", 72*1024, "bridge body")
const("src-tauri/src/plugins/bridge.rs", "const FRAME_INFLIGHT_CAP: i32 =", 16, "frame cap")
const("src-tauri/src/plugins/bridge.rs", "const QUEUE_CAP: usize =", 256, "event queue")
const("src-tauri/src/plugins/bridge.rs", "const POLL_TIMEOUT: Duration = Duration::from_secs(", 20, "poll timeout")

# --- cited line anchors -------------------------------------------------
def anchor(path, lineno, needle, label):
    lines = rd(path).splitlines()
    ok = lineno <= len(lines) and needle in lines[lineno-1]
    ck(f"anchor {label}:{lineno}", ok)

anchor("src-tauri/src/plugins/manifest.rs", 207, "Privilege tier. 1..=3", "tier comment")
anchor("src-tauri/src/plugins/manifest.rs", 422, "self.tier != 0", "tier check")
anchor("src-tauri/src/plugins/manifest.rs", 92, "pub fn risk_of", "risk_of")
anchor("src-tauri/src/plugins/manifest.rs", 361, "message_type_content_type", "content_type prefix")
anchor("src-tauri/src/plugins/bridge.rs", 377, "fn gate_send_payload", "bridge gate_send")
anchor("src/components/ChatWindow.tsx", 341, "startsWith('plugin:')", "ChatWindow plugin:")
anchor("src/components/DirectiveRenderer.tsx", 138, "pluginIdOf", "DirectiveRenderer pluginIdOf")
anchor("src/components/DirectiveRenderer.tsx", 63, "MAX_ROWS", "MAX_ROWS")
anchor("src-tauri/src/plugins/mod.rs", 2449, "fn echo_full_closed_loop", "echo closed loop")
anchor("src-tauri/src/plugins/mod.rs", 66, "MAX_CONSECUTIVE_FAULTS", "faults const")
anchor("src-tauri/src/plugins/mod.rs", 68, "ACTION_REPLY_TIMEOUT", "action const")
anchor("src-tauri/src/plugins/host_api.rs", 29, "PAYLOAD_MAX", "payload const")
anchor("src-tauri/src/plugins/mod.rs", 760, 'starts_with("plugin:")', "echo guard")
anchor("src-tauri/src/plugins/privileged.rs", 410, "fn takeover_url", "takeover_url")
anchor("src-tauri/tauri.conf.json", 22, "csp", "csp null")

# examples/hello plugin.json must satisfy the exact rules cited
import json
pj = json.load(open(f"{R}/examples/hello/plugin.json"))
ck("example id reverse-domain", re.fullmatch(r"[a-z0-9][a-z0-9-]*(\.[a-z0-9][a-z0-9-]*)+", pj["id"]) is not None)
ck("example api == '1'", pj["api"] == "1")
ck("example entry bare wasm", "/" not in pj["entry"] and pj["entry"].endswith(".wasm"))
ck("example perms in vocab", set(pj["permissions"]) <= {"read:messages","send:messages","render:custom_message","ui:chat-input-menu","storage","access:network","native:fs","ui:override","native:lib"})
ck("example msg type namespaced", all(t["type"].startswith(pj["id"] + "/") for t in pj["message_types"]))
ck("example msg type matches lib.rs", pj["message_types"][0]["type"] in rd("examples/hello/src/lib.rs"))

fails = [n for n, ok in checks if not ok]
print(f"{len(checks) - len(fails)}/{len(checks)} PASS")
for n in fails:
    print("FAIL:", n)
sys.exit(1 if fails else 0)
