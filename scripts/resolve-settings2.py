#!/usr/bin/env python3
"""Resolve SettingsModal.tsx (3 blocks), line-based (no regex):
master's privacy/relay design + sandbox client-side URL validation."""
import sys

P = "/home/z/my-project/mwt/src/components/SettingsModal.tsx"
lines = open(P).read().split("\n")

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
assert len(blocks) == 3, [b[0] + 1 for b in blocks]

# ---- block 1: master privacyMode + relayError + my validateRelayUrl --------
i, m, q = blocks[0]
assert "privacyMode, setPrivacyMode" in lines[i + 1], lines[i + 1]
B1 = """  const [privacyMode, setPrivacyMode] = useState(false);
  const [relayError, setRelayError] = useState('');

  // Validate a custom relay address before it is persisted: must be a valid
  // URL with an http/https scheme and a non-empty host (localhost allowed).
  // Anything else is rejected client-side so garbage never reaches the Rust
  // network layer.
  const validateRelayUrl = (addr: string): boolean => {
    try {
      const u = new URL(addr);
      if (u.protocol !== 'https:' && u.protocol !== 'http:') return false;
      if (!u.hostname) return false;
      return true;
    } catch {
      return false;
    }
  };""".split("\n")
lines[i:q + 1] = B1

# ---- block 2: my getVersion + master's privacy_mode load --------------------
i, m, q = find_blocks()[0]
assert "getSetting('privacy_mode')" in lines[i + 1], lines[i + 1]
theirs = lines[m + 1:q]
B2 = []
for l in theirs:
    if "getSetting('relay_auto')" in l:
        B2.append(l.replace("getSetting('relay_auto')", "getSetting('privacy_mode')"))
    elif "setRelayAuto(" in l:
        B2.append("          setPrivacyMode(privacy === '1');")
    elif "const [auto, addr]" in l:
        B2.append("        .then(([privacy, addr]) => {")
    else:
        B2.append(l)
lines[i:q + 1] = B2

# ---- block 3: keep master's privacy hints -----------------------------------
i, m, q = find_blocks()[0]
assert "{privacyMode && (" in lines[i + 1], lines[i + 1]
lines[i:q + 1] = lines[i + 1:m]

src = "\n".join(lines)

def rep(old, new):
    global src
    if old not in src:
        sys.exit(f"pattern not found:\n{old[:150]}")
    src = src.replace(old, new)

# ---- saveRelay: master's clear-to-empty semantics + my validation -----------
rep("""  const saveRelay = () => {
    // Saving an empty address clears the private relay, which is meaningful
    // in privacy mode (pure P2P) and allowed in normal mode (N0 only).
    api
      .setSetting('relay_addr', relay.trim())
      .then(() => showToast(t('settings.saved'), 'ok'))
      .catch((e) => showToast(String(e), 'err'));
  };""",
"""  const saveRelay = () => {
    const addr = relay.trim();
    // Saving an empty address clears the private relay, which is meaningful
    // in privacy mode (pure P2P) and allowed in normal mode (N0 only).
    if (addr && !validateRelayUrl(addr)) {
      setRelayError(t('settings.relayInvalidUrl'));
      showToast(t('settings.relayInvalidUrl'), 'err');
      return;
    }
    setRelayError('');
    api
      .setSetting('relay_addr', addr)
      .then(() => showToast(t('settings.saved'), 'ok'))
      .catch((e) => showToast(String(e), 'err'));
  };""")

# ---- private-relay input: error styling + error line ------------------------
rep("""                <input
                  className="input-field text-xs flex-1 font-mono"
                  placeholder={t('settings.privateRelayPlaceholder')}
                  value={relay}
                  onChange={(e) => setRelay(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') saveRelay();
                  }}
                />
                <button className="btn-secondary text-xs shrink-0" onClick={saveRelay}>
                  {t('common.save')}
                </button>
              </div>
              <p className="text-[11px] text-text-secondary mt-1">""",
"""                <input
                  className={`input-field text-xs flex-1 font-mono ${relayError ? 'border-red-500' : ''}`}
                  placeholder={t('settings.privateRelayPlaceholder')}
                  value={relay}
                  onChange={(e) => {
                    setRelay(e.target.value);
                    if (relayError) setRelayError('');
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') saveRelay();
                  }}
                />
                <button className="btn-secondary text-xs shrink-0" onClick={saveRelay}>
                  {t('common.save')}
                </button>
              </div>
              {relayError && (
                <p className="text-[11px] text-red-500 mt-1">{relayError}</p>
              )}
              <p className="text-[11px] text-text-secondary mt-1">""")

open(P, "w").write(src)
bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("SettingsModal markers left:", len(bad))
print("relayAuto refs:", src.count("relayAuto"), "| relay_auto:", src.count("relay_auto"))
print("privacyMode:", src.count("privacyMode"),
      "| validateRelayUrl:", src.count("validateRelayUrl"),
      "| relayError:", src.count("relayError"))
print("saveRelay defs:", src.count("const saveRelay"))
print("getVersion:", src.count("getVersion"))
