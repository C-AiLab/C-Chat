#!/usr/bin/env python3
"""Final cleanups: drop deep-link/clipboard plugins (superseded by the
tested invite-code + navigator.clipboard implementations), keep
single-instance; resolve gen/schemas + Cargo.lock conflicts to mine."""
import json
import os
import sys

def rep(path, old, new):
    src = open(path).read()
    if old not in src:
        sys.exit(f"{path}: pattern not found:\n{old[:150]}")
    open(path, "w").write(src.replace(old, new))

# 1. main.rs: plugin inits + deep-link scheme registration
P = "/home/z/my-project/mwt/src-tauri/src/main.rs"
rep(P, """    let app = builder
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())""",
       """    let app = builder
        .plugin(tauri_plugin_dialog::init())""")
rep(P, """            // Static schemes are registered by installers only; this is a
            // portable executable, so register `cchat://` at runtime.
            #[cfg(any(windows, target_os = "linux"))]
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                if let Err(e) = app.deep_link().register_all() {
                    error!(error = %e, "Failed to register cchat:// deep link scheme");
                }
            }
""", "")

# 2. capabilities: drop the dropped plugins' permissions
P = "/home/z/my-project/mwt/src-tauri/capabilities/default.json"
rep(P, """    "notification:default",
    "clipboard-manager:allow-write-text",
    "deep-link:default"
  ]""",
       """    "notification:default"
  ]""")

# 3. tauri.conf.json: drop the deep-link scheme config
P = "/home/z/my-project/mwt/src-tauri/tauri.conf.json"
rep(P, """  "plugins": {
    "deep-link": {
      "desktop": {
        "schemes": ["cchat"]
      }
    }
  },
""", "")

# 4. Cargo.toml: single-instance stays (no deep-link feature); drop the rest
P = "/home/z/my-project/mwt/src-tauri/Cargo.toml"
rep(P, """tauri-plugin-clipboard-manager = "2"
tauri-plugin-deep-link = "2"
tauri-plugin-single-instance = { version = "2", features = ["deep-link"] }""",
       """tauri-plugin-single-instance = "2\"""")

# 5. package.json: drop the plugin JS deps
P = "/home/z/my-project/mwt/package.json"
rep(P, """    "@tauri-apps/plugin-clipboard-manager": "^2.5.0",
    "@tauri-apps/plugin-deep-link": "^2.6.2",
""", "")

# 6. delete the deep-link invite helpers
for f in ["/home/z/my-project/mwt/src/lib/invite.ts", "/home/z/my-project/mwt/src/components/InviteCard.tsx"]:
    if os.path.exists(f):
        os.remove(f)
print("invite files deleted:",
      not os.path.exists("/home/z/my-project/mwt/src/lib/invite.ts"),
      not os.path.exists("/home/z/my-project/mwt/src/components/InviteCard.tsx"))

# 7. GroupSettingsModal: copy the code itself (no plugin, no invite links)
P = "/home/z/my-project/mwt/src/components/GroupSettingsModal.tsx"
rep(P, """  const copyInviteLink = async (code: string) => {
    if (!profile?.peer_id) return;
    try {
      await writeText(buildInviteLink(profile.peer_id, code));
      showToast(t('common.copied'), 'ok', 1500);
    } catch (e) {
      showToast(String(e), 'err');
    }
  };""",
       """  // Copy the invite code itself: joining goes through the code-entry UI
  // (no OS deep links to register or clean up).
  const copyInviteCode = async (code: string) => {
    try {
      await navigator.clipboard.writeText(code);
      showToast(t('common.copied'), 'ok');
    } catch {
      /* clipboard unavailable — ignore */
    }
  };""")
rep(P, """                          title={t('groups.copyInviteLink')}
                          onClick={() => copyInviteLink(c.code)}""",
       """                          title={t('groups.copyInviteCode')}
                          onClick={() => copyInviteCode(c.code)}""")
src = open(P).read()
for line in list(src.split("\n")):
    if "writeText" in line and "import" in line:
        src = src.replace(line + "\n", "")
    if "buildInviteLink" in line and "import" in line:
        src = src.replace(line + "\n", "")
open(P, "w").write(src)
print("GroupSettingsModal: writeText left:", src.count("writeText"),
      "| buildInviteLink left:", src.count("buildInviteLink"))

# 8. gen/schemas + Cargo.lock conflicts: take mine (theirs side)
def take_theirs(path):
    lines = open(path).read().split("\n")
    out, i = [], 0
    while i < len(lines):
        if lines[i].startswith("<<<<<<<"):
            j = i + 1
            while not lines[j].startswith("======="):
                j += 1
            k = j + 1
            while not lines[k].startswith(">>>>>>>"):
                k += 1
            out.extend(lines[j+1:k])
            i = k + 1
        else:
            out.append(lines[i])
            i += 1
    open(path, "w").write("\n".join(out))
    bad = [l for l in open(path).read().split("\n")
           if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
    return len(bad)

for f in ["src-tauri/gen/schemas/acl-manifests.json",
          "src-tauri/gen/schemas/capabilities.json",
          "src-tauri/gen/schemas/desktop-schema.json",
          "src-tauri/gen/schemas/linux-schema.json",
          "src-tauri/Cargo.lock"]:
    p = f"/home/z/my-project/mwt/{f}"
    if os.path.exists(p):
        print(f, "markers left:", take_theirs(p))

# sanity: no conflict markers anywhere in the tree
import subprocess
r = subprocess.run(["grep", "-rl", "<<<<<<< cb78aae", "/home/z/my-project/mwt/src", "/home/z/my-project/mwt/src-tauri"],
                   capture_output=True, text=True)
print("files with markers left:", r.stdout.strip() or "NONE")
