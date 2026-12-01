#!/usr/bin/env python3
"""Post-resolution fixes that were applied inline in the first merge pass.

Runs AFTER resolve-frontend1.py + resolve-settings2.py + resolve-commands.py +
resolve-chatwindow.py + resolve-cleanup.py:
  1. Main.tsx: drop the stray </div> leaked from master's flex-col wrapper.
  2. SettingsModal.tsx: .then(([auto, addr])) -> ([privacy, addr]).
  3. commands/mod.rs: send_group_file -> async (+ .await), drop orphan marker.
  4. appStore.ts: re-add the privacy-rejected toast listener (frontend1's
     block-3 replacement dropped master's side).
  5. ChatWindow.tsx: drop the now-unused `const isText` helper.
  6. events.rs: drop any remaining orphan >>>>>>> marker lines.
"""
import sys

def rep(path, old, new):
    src = open(path).read()
    if old not in src:
        sys.exit(f"{path}: pattern not found:\n{old[:150]}")
    open(path, "w").write(src.replace(old, new))

def drop_lines_starting(path, prefix):
    src = open(path).read()
    lines = [l for l in src.split("\n") if not l.startswith(prefix)]
    open(path, "w").write("\n".join(lines))

MW = "/home/z/my-project/mwt"

# 1. Main.tsx stray </div>
rep(f"{MW}/src/pages/Main.tsx",
    """      <main className="flex-1 flex min-w-0">
        <ChatWindow />
      </main>
      </div>
""",
    """      <main className="flex-1 flex min-w-0">
        <ChatWindow />
      </main>
""")
print("Main.tsx: stray </div> removed")

# 2. SettingsModal destructure name
rep(f"{MW}/src/components/SettingsModal.tsx",
    """        .then(([auto, addr]) => {
          setPrivacyMode(privacy === '1');
          setRelay(addr ?? '');
        })""",
    """        .then(([privacy, addr]) => {
          setPrivacyMode(privacy === '1');
          setRelay(addr ?? '');
        })""")
print("SettingsModal: destructure fixed")

# 3. commands: async send_group_file + orphan marker
P = f"{MW}/src-tauri/src/commands/mod.rs"
src = open(P).read()
old_sig = """#[tauri::command]
pub fn send_group_file(
    mgr: State<'_, Arc<AccountManager>>,"""
if old_sig in src:
    src = src.replace(old_sig, """#[tauri::command]
pub async fn send_group_file(
    mgr: State<'_, Arc<AccountManager>>,""")
    src = src.replace(
        "    files::send_group_file(&state, &app, &chat_id, &file_path)\n}",
        "    files::send_group_file(&state, &app, &chat_id, &file_path).await\n}")
    open(P, "w").write(src)
    print("commands: send_group_file async")
else:
    print("commands: send_group_file already async:", "pub async fn send_group_file" in src)
drop_lines_starting(P, ">>>>>>> baac8347")
src = open(P).read()
print("commands markers left:",
      len([l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]))

# 4. appStore: privacy-rejected listener (frontend1 kept only the netStatus side)
P = f"{MW}/src/stores/appStore.ts"
src = open(P).read()
anchor = """  // --- Real network status (P2-2) -------------------------------------------"""
listener = """  // Privacy mode (master line): a peer refused our relayed connection.
  // Surface a dedicated explanation instead of a generic connect error.
  listenEvent<string>(EVENTS.privacyRejected, () => {
    get().showToast(i18n.t('common.peerPrivacyRejected'), 'err', 6000);
  });

"""
if "EVENTS.privacyRejected" not in src:
    if anchor not in src:
        sys.exit("appStore: netStatus listener anchor not found")
    src = src.replace(anchor, listener + anchor, 1)
    open(P, "w").write(src)
    print("appStore: privacyRejected listener re-added")
else:
    print("appStore: privacyRejected listener already present")

# 5. ChatWindow: unused isText helper
P = f"{MW}/src/components/ChatWindow.tsx"
src = open(P).read()
src = src.replace("  const isText = msg.content_type === 'text';\n", "")
open(P, "w").write(src)
print("ChatWindow: isText refs:", src.count("isText"))

# 6. events.rs orphan markers (safety net)
drop_lines_starting(f"{MW}/src-tauri/src/events.rs", ">>>>>>> baac8347")
print("events.rs: orphan markers dropped")

# global sanity: no markers anywhere
import subprocess
r = subprocess.run(["grep", "-rl", "<<<<<<< cb78aae", f"{MW}/src", f"{MW}/src-tauri"],
                   capture_output=True, text=True)
print("files with markers:", r.stdout.strip() or "NONE")
