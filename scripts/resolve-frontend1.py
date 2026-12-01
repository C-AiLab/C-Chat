#!/usr/bin/env python3
"""Resolve App.tsx (1), Main.tsx (2), appStore.ts (3) conflicts + cleanups."""
import os
import sys

def resolve(path, old, new):
    src = open(path).read()
    if old not in src:
        sys.exit(f"{path}: pattern not found:\n{old[:150]}")
    src = src.replace(old, new)
    open(path, "w").write(src)

# ---------------- App.tsx: mine (SwitchMask) + no DeepLinkHandler -----------
APP = "/home/z/my-project/mwt/src/App.tsx"
src = open(APP).read()
# drop the import and usage
src = src.replace("import DeepLinkHandler from './components/DeepLinkHandler';\n", "")
src = src.replace("        <DeepLinkHandler />\n", "")
open(APP, "w").write(src)
# resolve the single conflict: take theirs (mine), minus marker scaffolding
lines = src.split("\n")
out, i = [], 0
while i < len(lines):
    if lines[i].startswith("<<<<<<<"):
        j = i + 1
        while not lines[j].startswith("======="):
            j += 1
        j += 1
        while not lines[j].startswith(">>>>>>>"):
            out.append(lines[j])
            j += 1
        i = j + 1
    else:
        out.append(lines[i])
        i += 1
src = "\n".join(out)
open(APP, "w").write(src)
bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("App.tsx markers left:", len(bad), "| deep-link refs:", src.count("DeepLink"))

# delete the deep-link component (its plugin dep is dropped as superseded by
# the tested invite-code implementation)
os.path.exists("/home/z/my-project/mwt/src/components/DeepLinkHandler.tsx") and os.remove(
    "/home/z/my-project/mwt/src/components/DeepLinkHandler.tsx")
print("DeepLinkHandler.tsx deleted:", not os.path.exists("/home/z/my-project/mwt/src/components/DeepLinkHandler.tsx"))

# ---------------- Main.tsx: mine (net lamp) ----------------------------------
MAIN = "/home/z/my-project/mwt/src/pages/Main.tsx"
src = open(MAIN).read()
lines = src.split("\n")
out, i = [], 0
while i < len(lines):
    if lines[i].startswith("<<<<<<<"):
        ours, theirs = [], []
        j = i + 1
        while not lines[j].startswith("======="):
            ours.append(lines[j]); j += 1
        j += 1
        while not lines[j].startswith(">>>>>>>"):
            theirs.append(lines[j]); j += 1
        out.extend(theirs)
        i = j + 1
    else:
        out.append(lines[i])
        i += 1
src = "\n".join(out)

# remove master's auto-merged leftovers (selector + banner vars)
src = src.replace("  const networkStatus = useAppStore((s) => s.networkStatus);\n", "")
import re
src = re.sub(
    r"\n    const statusColor =\n(?:.*\n)*?      : t\('network\.offline'\);\n", "\n", src)
open(MAIN, "w").write(src)
bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("Main.tsx markers left:", len(bad), "| networkStatus refs:", src.count("networkStatus"))

# ---------------- appStore.ts: mine fields + both listeners -----------------
STORE = "/home/z/my-project/mwt/src/stores/appStore.ts"
src = open(STORE).read()

# block 1 + 2: keep mine (drop master's networkStatus field/state)
src = src.replace("""<<<<<<< cb78aae
    /** Real transport connectivity reported by the network loop. */
    networkStatus: NetworkStatus;
=======
""", "")
src = src.replace("""<<<<<<< cb78aae
    networkStatus: 'reconnecting',
=======
""", "")

# block 3: keep both listeners (privacy toast + my netStatus)
src = src.replace("""<<<<<<< cb78aae
    listenEvent<string>(EVENTS.privacyRejected, () => {
      get().showToast(i18n.t('common.peerPrivacyRejected'), 'err', 6000);
=======
""", "")

# remove master's auto-merged leftovers
src = src.replace("  type NetworkStatus,\n", "")
src = src.replace("""      api
        .getNetworkStatus()
        .then((networkStatus) => set({ networkStatus }))
        .catch(() => {});
""", "")
src = re.sub(
    r"\n    listenEvent<NetworkStatus>\(EVENTS\.networkStatus, \(status\) => \{\n"
    r"      set\(\(\) => \(\{ networkStatus: status \}\)\);\n"
    r"    \}\);\n", "\n", src)

lines = [l for l in src.split("\n") if not l.startswith((">>>>>>> baac8347",))]
src = "\n".join(lines)
open(STORE, "w").write(src)
bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("appStore.ts markers left:", len(bad),
      "| networkStatus refs:", src.count("networkStatus"),
      "| privacyRejected:", src.count("privacyRejected"),
      "| netStatus:", src.count("netStatus:"))
