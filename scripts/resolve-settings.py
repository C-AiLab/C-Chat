#!/usr/bin/env python3
"""Resolve SettingsModal.tsx (3 blocks): master's privacy/relay design +
my client-side URL validation."""
import sys

P = "/home/z/my-project/mwt/src/components/SettingsModal.tsx"
src = open(P).read()

def rep(old, new):
    global src
    if old not in src:
        sys.exit(f"pattern not found:\n{old[:150]}")
    src = src.replace(old, new)

# Block 1: master's privacyMode state + my relayError + validateRelayUrl.
# The merged saveRelay below (master's auto-merged one) keeps the single
# definition; my old saveRelay inside the block is dropped.
rep("""<<<<<<< cb78aae
  const [privacyMode, setPrivacyMode] = useState(false);
=======
  const [relayAuto, setRelayAuto] = useState(true);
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
  };

  const saveRelay = () => {
    const addr = relay.trim();
    if (!addr) return;
    if (!validateRelayUrl(addr)) {
      setRelayError(t('settings.relayInvalidUrl'));
      showToast(t('settings.relayInvalidUrl'), 'err');
      return;
    }
    setRelayError('');
    api.setSetting('relay_addr', addr);
    showToast(t('settings.saved'), 'ok');
  };
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""  const [privacyMode, setPrivacyMode] = useState(false);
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
  };""")

# Enhance the (single) master saveRelay with my validation.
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

# Block 2: my getVersion + master's privacy_mode/relay_addr load.
rep("""<<<<<<< cb78aae
      Promise.all([api.getSetting('privacy_mode'), api.getSetting('relay_addr')])
        .then(([privacy, addr]) => {
          setPrivacyMode(privacy === '1');
=======
      getVersion()
        .then((v) => {
          if (v) setVersion(v);
        })
        .catch(() => {});
      Promise.all([api.getSetting('relay_auto'), api.getSetting('relay_addr')])
        .then(([auto, addr]) => {
          setRelayAuto(auto !== '0');
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""      getVersion()
        .then((v) => {
          if (v) setVersion(v);
        })
        .catch(() => {});
      Promise.all([api.getSetting('privacy_mode'), api.getSetting('relay_addr')])
        .then(([privacy, addr]) => {
          setPrivacyMode(privacy === '1');""")

# Block 3: master's privacy hints; drop my relayAuto branch UI.
import re
m = re.search(r"<<<<<<< cb78aae\n(?:.*\n)*?=======(.*?)>>>>>>> baac8347[^\n]*\n", src, re.S)
if not m:
    sys.exit("block 3 not found")
ours = m.group(0)
# ours side = master's privacy hints
ours_master = ours.split("=======")[0].replace("<<<<<<< cb78aae\n", "")
src = src.replace(ours, ours_master)

# Enhance master's private-relay input with my error styling + hint.
rep("""            <div className="mt-3">
              <h3 className="text-xs font-medium mb-1.5">{t('settings.privateRelay')}</h3>
              <div className="flex gap-1.5">
                <input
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
              <p className="text-[11px] text-text-secondary mt-1">
                {privacyMode ? t('settings.privateRelayHint') : t('settings.relayServerHint')}
              </p>
            </div>""",
"""            <div className="mt-3">
              <h3 className="text-xs font-medium mb-1.5">{t('settings.privateRelay')}</h3>
              <div className="flex gap-1.5">
                <input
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
              <p className="text-[11px] text-text-secondary mt-1">
                {privacyMode ? t('settings.privateRelayHint') : t('settings.relayServerHint')}
              </p>
            </div>""")

open(P, "w").write(src)
bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("SettingsModal markers left:", len(bad))
print("relayAuto refs:", src.count("relayAuto"))
for probe in ["privacyMode", "validateRelayUrl", "relayError", "getVersion", "saveRelay"]:
    print(probe, ":", src.count(probe))
