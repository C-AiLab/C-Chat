// Config portability panel (B1): .ccconfig export / import.
//
// Sits in the settings modal next to (and visually below) the .ccdata account
// backup. The .ccconfig package carries the ENVIRONMENT — settings, plugin
// manifest + three-state grants, UI preferences — never keys or messages,
// which is why the export is plaintext by default (see the explanatory copy
// below) with optional password encryption.

import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { open, save } from '@tauri-apps/plugin-dialog';
import {
  api,
  type ImportPreview,
  type ApplyConfigOutcome,
  type AccountInfo,
} from '../lib/api';
import { useAppStore } from '../stores/appStore';

/** localStorage whitelist — MUST mirror config_portability::UI_PREF_KEYS.
 *  `cchat-dev-mode` is deliberately absent: developer mode is per-account,
 *  per-machine and never travels inside an export package. */
const UI_PREF_KEYS = [
  'cchat-lang',
  'cchat-dark',
  'cchat-theme-color',
  'cchat-texture',
  'cchat-notify-content',
  'cchat-muted-chats',
] as const;

/** Collect the whitelisted ui prefs for export. Shared with the backup
 *  exporter, which embeds a .ccconfig package inside a .ccdata container. */
export function collectUiPrefs(): string {
  const ui: Record<string, string> = {};
  for (const k of UI_PREF_KEYS) {
    const v = localStorage.getItem(k);
    if (v !== null) ui[k] = v;
  }
  return JSON.stringify(ui);
}

type Mode = 'idle' | 'export' | 'import';
type ImportStage = 'pick' | 'password' | 'summary' | 'done';

export default function ConfigPortability() {
  const { t } = useTranslation();
  const showToast = useAppStore((s) => s.showToast);
  const [mode, setMode] = useState<Mode>('idle');

  // -- export --------------------------------------------------------------
  const [encrypt, setEncrypt] = useState(false);
  const [exportPw, setExportPw] = useState('');
  const [busy, setBusy] = useState(false);

  const doExport = async () => {
    if (busy) return;
    if (encrypt && !exportPw) return;
    const selected = await save({
      title: t('portability.saveDialogTitle'),
      defaultPath: 'cchat-config',
      filters: [{ name: 'C-Chat config', extensions: ['ccconfig'] }],
    });
    if (!selected) return;
    setBusy(true);
    try {
      const out = await api.exportConfig(
        collectUiPrefs(),
        selected,
        encrypt ? exportPw : null,
      );
      showToast(
        t('portability.exported', { settings: out.settings_count, plugins: out.plugins_count }),
        'ok',
      );
      setExportPw('');
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  // -- import ----------------------------------------------------------------
  const [stage, setStage] = useState<ImportStage>('pick');
  const [path, setPath] = useState('');
  const [password, setPassword] = useState('');
  const [preview, setPreview] = useState<ImportPreview | null>(null);
  const [outcome, setOutcome] = useState<ApplyConfigOutcome | null>(null);
  const [overwrite, setOverwrite] = useState<Set<string>>(new Set());
  const [accounts, setAccounts] = useState<AccountInfo[]>([]);
  const [target, setTarget] = useState<string>('');
  const [err, setErr] = useState('');

  useEffect(() => {
    if (mode === 'import') {
      api
        .listAccounts()
        .then((list) => {
          setAccounts(list);
          const active = list.find((a) => a.is_active);
          setTarget(active ? active.account_id : '');
        })
        .catch(() => {});
    }
  }, [mode]);

  const runPreview = async (pw: string | null) => {
    if (busy) return;
    setBusy(true);
    setErr('');
    try {
      const p = await api.previewConfigImport(path, pw, target || null);
      setPreview(p);
      setOverwrite(new Set());
      setStage('summary');
    } catch (e) {
      const msg = String(e);
      if (msg.includes('password required')) {
        setStage('password');
        setErr('');
      } else if (msg.includes('wrong password')) {
        setErr(t('portability.wrongPassword'));
      } else {
        setErr(msg);
      }
    } finally {
      setBusy(false);
    }
  };

  const pickFile = async () => {
    const selected = await open({
      multiple: false,
      title: t('portability.openDialogTitle'),
      filters: [{ name: 'C-Chat config', extensions: ['ccconfig'] }],
    });
    if (!selected || typeof selected !== 'string') return;
    setPath(selected);
    setPreview(null);
    setOutcome(null);
    setPassword('');
    setStage('pick');
    await runPreview(null);
  };

  const doApply = async () => {
    if (!preview || busy) return;
    setBusy(true);
    setErr('');
    try {
      const out = await api.applyConfigImport(
        preview.token,
        Array.from(overwrite),
      );
      // The DB side committed atomically; now write the whitelisted ui prefs
      // (idempotent, retryable — D9). Rust cannot reach WebView storage.
      // NOTE: writing localStorage is not the same as the prefs TAKING
      // EFFECT — the app store reads localStorage once at startup
      // (appStore.ts), so the done screen must tell the user to restart.
      for (const [k, v] of Object.entries(out.ui_prefs)) {
        try {
          localStorage.setItem(k, v);
        } catch {
          /* storage unavailable — prefs just won't apply until restart */
        }
      }
      // Session flag (legacy: the plugin list / permission cards that used to
      // refresh live via the plugin-registry-changed event no longer exist —
      // the plugin subsystem was removed; imported plugin rows land in the
      // inert legacy tables only — docs/PLUGIN_EXCISION.md).
      useAppStore.getState().markConfigImported();
      setOutcome(out);
      setStage('done');
    } catch (e) {
      const msg = String(e);
      if (msg.includes('unknown or expired import token')) {
        // The 15-minute preview window lapsed (or the token was already
        // consumed) — the file must be re-picked for a fresh preview.
        setErr(t('portability.tokenExpired'));
        setPreview(null);
        setStage('pick');
      } else {
        setErr(msg);
      }
    } finally {
      setBusy(false);
    }
  };

  const closeImport = () => {
    if (preview && stage !== 'done') {
      api.cancelConfigImport(preview.token).catch(() => {});
    }
    setMode('idle');
    setStage('pick');
    setPreview(null);
    setOutcome(null);
    setOverwrite(new Set());
    setPassword('');
    setErr('');
  };

  const toggleOverwrite = (id: string) => {
    setOverwrite((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const s = preview?.summary;

  return (
    <div>
      <h3 className="text-sm font-medium mb-2">{t('portability.title')}</h3>
      {mode === 'idle' && (
        <div>
          <p className="text-[11px] text-text-secondary mb-2">
            {t('portability.hint')}
          </p>
          <div className="flex gap-1.5">
            <button className="btn-secondary text-xs flex-1" onClick={() => setMode('export')}>
              ⬆ {t('portability.exportButton')}
            </button>
            <button className="btn-secondary text-xs flex-1" onClick={() => setMode('import')}>
              ⬇ {t('portability.importButton')}
            </button>
          </div>
        </div>
      )}

      {mode === 'export' && (
        <div className="space-y-2">
          <p className="text-[11px] text-text-secondary">
            {t('portability.exportWhyPlain')}
          </p>
          <label className="flex items-center gap-2 text-xs cursor-pointer">
            <input
              type="checkbox"
              checked={encrypt}
              onChange={(e) => setEncrypt(e.target.checked)}
            />
            {t('portability.encryptLabel')}
          </label>
          {encrypt && (
            <input
              type="password"
              className="input-field text-xs w-full"
              placeholder={t('portability.passwordPlaceholder')}
              value={exportPw}
              onChange={(e) => setExportPw(e.target.value)}
            />
          )}
          <div className="flex gap-1.5">
            <button
              className="btn-primary text-xs flex-1"
              onClick={doExport}
              disabled={busy || (encrypt && !exportPw)}
            >
              {busy ? t('common.loading') : t('portability.exportPick')}
            </button>
            <button className="btn-secondary text-xs" onClick={() => setMode('idle')}>
              {t('common.cancel')}
            </button>
          </div>
        </div>
      )}

      {mode === 'import' && (
        <div className="space-y-2.5">
          {/* target profile */}
          {stage === 'pick' || stage === 'password' ? (
            <div>
              <div className="text-[11px] text-text-secondary mb-1">
                {t('portability.targetProfile')}
              </div>
              <select
                className="input-field text-xs w-full"
                value={target}
                onChange={(e) => setTarget(e.target.value)}
              >
                {accounts.map((a) => (
                  <option key={a.account_id} value={a.account_id}>
                    {a.is_active ? '● ' : ''}
                    {a.username || a.account_id}
                  </option>
                ))}
              </select>
            </div>
          ) : null}

          {stage === 'pick' && (
            <button
              className="btn-secondary text-xs w-full"
              onClick={pickFile}
              disabled={busy}
            >
              {t('portability.importPick')}
            </button>
          )}

          {stage === 'password' && (
            <div className="space-y-2">
              <p className="text-[11px] text-text-secondary">
                {t('portability.needPassword')}
              </p>
              <input
                type="password"
                className="input-field text-xs w-full"
                placeholder={t('portability.passwordPlaceholder')}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && password) runPreview(password);
                }}
              />
              <div className="flex gap-1.5">
                <button
                  className="btn-primary text-xs flex-1"
                  onClick={() => runPreview(password)}
                  disabled={busy || !password}
                >
                  {busy ? t('common.loading') : t('common.confirm')}
                </button>
                <button className="btn-secondary text-xs" onClick={closeImport}>
                  {t('common.cancel')}
                </button>
              </div>
            </div>
          )}

          {stage === 'summary' && s && (
            <div className="space-y-2.5">
              <div className="text-xs font-medium">{t('portability.previewTitle')}</div>

              {/* counts */}
              <ul className="text-[11px] text-text-secondary space-y-0.5">
                <li>
                  · {t('portability.settingsCount', { count: s.settings.length })}
                </li>
                <li>· {t('portability.uiPrefsCount', { count: s.ui_prefs.length })}</li>
                <li>
                  ·{' '}
                  {t('portability.pluginsCount', {
                    news: s.plugins_new.length,
                    conflicts: s.plugins_conflicts.length,
                  })}
                </li>
                {s.l4_reauth.length > 0 && (
                  <li className="text-amber-600 dark:text-amber-400">
                    · {t('portability.l4Count', { count: s.l4_reauth.length })}
                  </li>
                )}
                {s.awaiting_package.length > 0 && (
                  <li>
                    · {t('portability.awaitingCount', { count: s.awaiting_package.length })}
                  </li>
                )}
                {s.compliance_reconfirmation && (
                  <li className="text-amber-600 dark:text-amber-400">
                    · {t('portability.complianceNote')}
                  </li>
                )}
                {s.skipped_sections.length > 0 && (
                  <li>
                    · {t('portability.skippedSections')}:{' '}
                    {s.skipped_sections.map((x) => x.name).join(', ')}
                  </li>
                )}
              </ul>

              {/* settings diff */}
              {s.settings.length > 0 && (
                <div className="rounded-lg border p-2 space-y-0.5 max-h-28 overflow-y-auto">
                  {s.settings.map((d) => (
                    <div key={d.key} className="text-[11px] font-mono">
                      <span className="text-text-secondary">{d.key}:</span>{' '}
                      <span className="line-through opacity-60">
                        {d.old_value ?? '∅'}
                      </span>{' '}
                      → {d.new_value}
                    </div>
                  ))}
                </div>
              )}

              {/* conflicts with overwrite checkboxes */}
              {s.plugins_conflicts.length > 0 && (
                <div className="space-y-1">
                  <div className="text-[11px] text-text-secondary">
                    {t('portability.conflictHint')}
                  </div>
                  {s.plugins_conflicts.map((c) => (
                    <label
                      key={c.id}
                      className="flex items-start gap-2 text-[11px] rounded-lg border p-2 cursor-pointer"
                    >
                      <input
                        type="checkbox"
                        className="mt-0.5"
                        checked={overwrite.has(c.id)}
                        onChange={() => toggleOverwrite(c.id)}
                      />
                      <span className="min-w-0">
                        <span className="font-mono">{c.id}</span>
                        <span className="text-text-secondary">
                          {' '}
                          {c.local_version} → {c.package_version}
                        </span>
                        {c.version_mismatch && (
                          <span className="text-amber-600 dark:text-amber-400">
                            {' '}
                            ⚠ {t('portability.versionMismatch')}
                          </span>
                        )}
                      </span>
                    </label>
                  ))}
                </div>
              )}

              {/* warnings */}
              {s.warnings.length > 0 && (
                <div className="text-[11px] text-text-secondary max-h-20 overflow-y-auto">
                  {s.warnings.map((w, i) => (
                    <div key={i}>⚠ {w}</div>
                  ))}
                </div>
              )}

              {/* preview-token validity window (B1.1) */}
              <p className="text-[10px] text-text-secondary/70">
                {t('portability.tokenTtl')}
              </p>

              <div className="flex gap-1.5">
                <button
                  className="btn-primary text-xs flex-1"
                  onClick={doApply}
                  disabled={busy}
                >
                  {busy ? t('common.loading') : t('portability.applyButton')}
                </button>
                <button className="btn-secondary text-xs" onClick={closeImport}>
                  {t('common.cancel')}
                </button>
              </div>
            </div>
          )}

          {stage === 'done' && outcome && (
            <div className="space-y-2">
              <p className="text-xs text-primary font-medium">
                ✓ {t('portability.applied')}
              </p>
              {/* B1.1: explicit restart instruction — the ONE next step. The
                  done screen deliberately offers nothing but Close: no
                  further import/export from here. */}
              <div className="text-[11px] rounded-lg px-2.5 py-2 space-y-1 bg-amber-500/10 border border-amber-500/25 text-amber-700 dark:text-amber-300">
                <p className="font-medium">{t('portability.restartRequired')}</p>
                <p className="text-text-secondary">{t('portability.restartDetail')}</p>
                {outcome.restart_hint && (
                  <p>{t('portability.restartPrivacy')}</p>
                )}
              </div>
              {outcome.reconfirm_items.length > 0 && (
                <p className="text-[11px] text-amber-600 dark:text-amber-400 bg-amber-500/10 border border-amber-500/25 rounded-lg px-2.5 py-2">
                  {t('portability.reconfirmCount', {
                    count: outcome.reconfirm_items.length,
                  })}
                  {outcome.l4_reauth.length > 0 && (
                    <> — {t('portability.l4ReauthNote')}</>
                  )}
                </p>
              )}
              <button className="btn-secondary text-xs w-full" onClick={closeImport}>
                {t('common.close')}
              </button>
            </div>
          )}

          {err && <p className="text-[11px] text-red-500">{err}</p>}
        </div>
      )}
    </div>
  );
}
