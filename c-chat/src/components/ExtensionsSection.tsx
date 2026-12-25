import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { confirm, open } from '@tauri-apps/plugin-dialog';
import { openPath } from '@tauri-apps/plugin-opener';

import { api, type ExtensionAuditLine, type ExtensionInfo, type ExtLogLine } from '../lib/api';
import { themePackFromDeclared } from '../lib/themePack';
import { rawError } from '../lib/errorDetail';
import ChevronDown from './ChevronDown';
import ClipboardGrant from './ClipboardGrant';
import FolderGrants from './FolderGrants';
import { useAppStore } from '../stores/appStore';

/** Static code-side grading → colour. Never comes from the package. */
const RISK_STYLE: Record<string, string> = {
  low: 'text-text-secondary',
  medium: 'text-amber-600 dark:text-amber-400',
  high: 'text-orange-600 dark:text-orange-400',
  critical: 'text-red-600 dark:text-red-400 font-semibold',
};

const STATE_STYLE: Record<string, string> = {
  enabled: 'text-emerald-600 dark:text-emerald-400',
  disabled: 'text-text-secondary',
  fault: 'text-red-600 dark:text-red-400',
};

type GrantState = 'allow' | 'ask' | 'deny' | 'restricted';

/**
 * 卡 E：`restricted` 是"开着，但只在你圈的那一小块里"。它只在有东西可圈的
 * 门上出现（见 `can_restrict`），所以第四个 chip 不会出现在面板、主题这些
 * 没有"一块"可言的权限上。
 */
const STATES: GrantState[] = ['allow', 'restricted', 'ask', 'deny'];

/**
 * Host-chrome doors (panel, theme, commands, sidebar) have no act to interrupt:
 * a panel either exists or it does not. So they are green or red and nothing
 * else — an amber there would be a question with no moment to ask it in.
 */
const BINARY_STATES: GrantState[] = ['allow', 'deny'];

/**
 * The one place decisions are coloured: green = on, amber = waiting for the
 * user, red = off. These are fills over `.btn-chip`, so the frosted material
 * still shows through — colour is added, the glass is not replaced.
 */
const STATE_TONE: Record<GrantState, string> = {
  allow:
    'border-emerald-600/45 bg-emerald-500/15 text-emerald-700 dark:text-emerald-300 dark:border-emerald-400/45',
  ask:
    'border-amber-600/45 bg-amber-500/15 text-amber-700 dark:text-amber-300 dark:border-amber-400/45',
  deny:
    'border-red-600/45 bg-red-500/15 text-red-700 dark:text-red-300 dark:border-red-400/45',
  restricted:
    'border-sky-600/45 bg-sky-500/15 text-sky-700 dark:text-sky-300 dark:border-sky-400/45',
};

/**
 * The same three colours as a single dot, macOS style: the row states its
 * verdict on the right edge and nothing else moves. The dot is the control —
 * clicking it opens the three choices; picking one closes them again.
 */
const STATE_DOT: Record<GrantState, string> = {
  allow: 'bg-emerald-500 shadow-[0_0_0_3px_rgba(16,185,129,0.16)]',
  ask: 'bg-amber-500 shadow-[0_0_0_3px_rgba(245,158,11,0.16)]',
  deny: 'bg-red-500 shadow-[0_0_0_3px_rgba(239,68,68,0.16)]',
  restricted: 'bg-sky-500 shadow-[0_0_0_3px_rgba(14,165,233,0.18)]',
};

/** Rungs of the permission ladder, innermost first. */
const LAYER_ORDER = ['l1', 'l2', 'l3', 'l4'] as const;

type PermissionRow = ExtensionInfo['permissions'][number];

/**
 * Permission names contain colons (`read:messages`), and i18next treats a
 * colon as a namespace separator — `t('extensions.permDesc.read:messages')`
 * silently misses and renders nothing. So the catalogue is addressed by a
 * colon-free alias; anything unknown still gets a readable fallback.
 */
const PERM_KEY: Record<string, string> = {
  storage: 'storage',
  'read:messages': 'readMessages',
  'send:messages': 'sendMessages',
  'access:network': 'accessNetwork',
  http: 'http',
  notify: 'notify',
  'clipboard:write': 'clipboardWrite',
  'files:read:picked': 'filesReadPicked',
  'files:write:picked': 'filesWritePicked',
  'files:read:common': 'filesReadCommon',
  'files:write:common': 'filesWriteCommon',
  'read:messages:text': 'readMessagesText',
  'read:messages:media': 'readMessagesMedia',
  'send:messages:text': 'sendMessagesText',
  'send:messages:media': 'sendMessagesMedia',
  log: 'log',
  'ui:sidebar': 'uiSidebar',
  'ui:canvas': 'uiCanvas',
  'ui:theme': 'uiTheme',
  commands: 'commands',
  'screen:capture': 'screenCapture',
  'input:control': 'inputControl',
};

function permKey(name: string): string {
  return PERM_KEY[name] ?? name.replace(/[^a-zA-Z0-9]/g, '_');
}

/** The ladder as a number: bigger reaches further. Unknown sits past L4. */
const LAYER_LEVEL: Record<string, number> = { l1: 1, l2: 2, l3: 3, l4: 4 };
const PRESET_LEVELS = [1, 2, 3, 4] as const;

function layerLevel(layer?: string | null): number {
  return LAYER_LEVEL[layer ?? ''] ?? 5;
}

/**
 * What one permission should read when the user picks "reach this far".
 * Inside the radius it is allowed, beyond it denied. `ask` is never produced
 * here on purpose: a preset must be one click, and `ask` is a question the
 * host can only take while the package is off.
 */
function presetState(p: PermissionRow, level: number): 'allow' | 'deny' {
  return layerLevel(p.layer) <= level ? 'allow' : 'deny';
}

/** Which preset the current answers already spell, or null for "custom". */
function matchedPreset(perms: PermissionRow[]): number | null {
  for (const level of PRESET_LEVELS) {
    if (perms.every((p) => p.state === presetState(p, level))) return level;
  }
  return null;
}

/**
 * v2 extension list (card 2).
 *
 * Deliberately flat: no install wizard, no "plugin mode" switch. A package
 * shows up here because its folder exists; the two decisions the user owns are
 * the master switch and one switch per permission.
 */
export default function ExtensionsSection() {
  const { t } = useTranslation();
  const showToast = useAppStore((s) => s.showToast);
  const themePack = useAppStore((s) => s.themePack);
  const setThemePack = useAppStore((s) => s.setThemePack);
  const clearThemePack = useAppStore((s) => s.clearThemePack);
  const [list, setList] = useState<ExtensionInfo[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  /**
   * "Customise" per card. `undefined` means "follow the default": open when
   * some door asks first (the user should see which ones before the package
   * starts asking mid-action), closed once every row is a plain yes or no.
   */
  const [detailOpen, setDetailOpen] = useState<Record<string, boolean>>({});
  /** `extId:permission` → the row is showing its three choices. */
  const [tuneOpen, setTuneOpen] = useState<Record<string, boolean>>({});
  /**
   * Card 13: the package's own log, open per card. `undefined` = closed; an
   * empty array = opened and genuinely nothing written yet (which is a fact,
   * not a loading state).
   */
  const [logsFor, setLogsFor] = useState<Record<string, ExtLogLine[] | undefined>>({});
  /**
   * Card 19: the host's ledger, open per card. Same shape as the log above —
   * `undefined` means closed, and an empty array is a real answer.
   */
  const [auditFor, setAuditFor] = useState<Record<string, ExtensionAuditLine[] | undefined>>({});
  /**
   * Card 17: which card is one click away from being deleted. `null` = nobody;
   * a second click on the same card is the confirmation, so no dialog interrupts
   * a page the user is already reading.
   */
  const [pendingDelete, setPendingDelete] = useState<string | null>(null);

  const load = () => {
    api
      .listExtensions()
      .then((rows) => {
        setList(rows);
        // A pack whose package is gone (folder deleted, archive replaced by a
        // version without a theme) must come off here, or the window would keep
        // wearing a colour nothing in the list can account for.
        const worn = useAppStore.getState().themePack;
        if (worn) {
          const owner = rows.find((r) => r.id === worn.id && r.state === 'enabled');
          const stillShips =
            !!owner &&
            (worn.packId === 'custom'
              ? (owner.services ?? []).includes('theme')
              : (owner.themes ?? []).some((th) => th.id === worn.packId && th.reachable));
          if (!stillShips) clearThemePack();
        }
      })
      .catch((e) => showToast(String(e), 'err'));
  };

  /** 卡 E：可圈的对象——会话（好友 + 群）。域名来自包自己的声明，不用另取。 */
  const [peers, setPeers] = useState<Array<{ value: string; label: string }>>([]);

  const choicesFor = (p: PermissionRow): GrantState[] =>
    p.can_restrict ? STATES : p.each_time ? ['allow', 'ask', 'deny'] : BINARY_STATES;

  const candidatesFor = (e: ExtensionInfo, p: PermissionRow) =>
    p.name === 'http'
      ? (e.http?.hosts ?? []).map((h) => ({ value: h, label: h }))
      : peers;

  useEffect(() => {
    load();
    // 只有真的用到某个可圈的门时才需要这张表，但它是本地查询，先取一次比
    // 等用户点开某个包再异步补要简单。
    Promise.all([
      api.getFriends().catch(() => []),
      api.getGroups().catch(() => []),
    ]).then(([friends, groups]) => {
      setPeers([
        ...friends
          .filter((f) => f.is_accepted)
          .map((f) => ({ value: f.peer_id, label: f.username || f.peer_id.slice(0, 8) })),
        ...groups.map((g) => ({ value: g.topic, label: g.name || g.topic.slice(0, 8) })),
      ]);
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /**
   * One host error crosses this boundary and it is the one the user hits most:
   * putting a host-chrome door back to `ask` while the package runs. The
   * backend speaks English (it is a log line), the user reads Chinese — so
   * translate that one shape here.
   */
  const friendlyError = (raw: unknown): { text: string; detail?: string } => {
    const message = rawError(raw);
    // A host-chrome door cannot be put back to `ask` while the package runs:
    // there is no call to interrupt, so the question would have no moment.
    if (/^`(.+)` opens host chrome/i.test(message.trim())) {
      return { text: t('extensions.askNeedsOff'), detail: message };
    }
    return { text: message };
  };

  const run = async (id: string, fn: () => Promise<ExtensionInfo[]>) => {
    setBusy(id);
    try {
      setList(await fn());
    } catch (e) {
      const { text, detail } = friendlyError(e);
      showToast(text, 'err', undefined, detail);
      load();
    } finally {
      setBusy(null);
    }
  };

  const toggle = (e: ExtensionInfo) => {
    const turningOff = e.state === 'enabled';
    void run(e.id, () => api.setExtensionEnabled(e.id, !turningOff)).then(() => {
      // Card 16: a pack only exists while its package runs. Switching the
      // package off takes the colours off in the same breath, otherwise the
      // window would wear the theme of something that is not running.
      if (turningOff && themePack?.id === e.id) clearThemePack();
    });
  };

  const setPerm = (e: ExtensionInfo, permission: string, state: GrantState) =>
    run(e.id, () => api.setExtensionPermission(e.id, permission, state));

  /**
   * 卡 E：点"受限"时如果圈里还是空的，先让用户圈，而不是把门切成一个
   * 谁也进不来的状态——那种"开着但永远不动作"的开关解释不清。
   */
  const choosePerm = (e: ExtensionInfo, p: PermissionRow, state: GrantState) => {
    if (state === 'restricted' && (p.scopes ?? []).length === 0) {
      setTuneOpen((m) => ({ ...m, [`${e.id}:${p.name}`]: true }));
      showToast(t('extensions.scopeNeeded'), 'err');
      return;
    }
    setPerm(e, p.name, state);
    // 受限要顺手把圈画完，所以这一档不收起面板。
    if (state !== 'restricted') {
      setTuneOpen((m) => ({ ...m, [`${e.id}:${p.name}`]: false }));
    }
  };

  const toggleScope = (e: ExtensionInfo, p: PermissionRow, scope: string, present: boolean) =>
    run(e.id, () => api.setExtensionScope(e.id, p.name, scope, present));

  /**
   * L1–L4 are one-click pre-fills of the whole package: "let it reach this far
   * and no further". Everything inside the chosen radius is allowed, everything
   * beyond it is denied — so a radius is a real control, not just the label the
   * card uses to sort rows. One request per permission that actually changes,
   * then one list back, so the card redraws once.
   */
  const applyPreset = async (e: ExtensionInfo, level: number) => {
    setBusy(e.id);
    try {
      let rows = list;
      let changed = 0;
      for (const p of e.permissions) {
        const target = presetState(p, level);
        if (p.state === target) continue;
        rows = await api.setExtensionPermission(e.id, p.name, target);
        changed += 1;
      }
      setList(rows);
      showToast(
        changed === 0
          ? t('extensions.presetSame', { level })
          : t('extensions.presetDone', { n: changed, level }),
        'ok',
      );
    } catch (err) {
      const { text, detail } = friendlyError(err);
      showToast(text, 'err', undefined, detail);
      load();
    } finally {
      setBusy(null);
    }
  };

  /**
   * Card 17: off, then gone. The backend refuses a running package, so the one
   * button does it in order — switch off, wait, uninstall — and the theme comes
   * off with it for the same reason the toggle takes it off.
   */
  const uninstall = async (e: ExtensionInfo) => {
    setBusy(e.id);
    try {
      let rows = list;
      if (e.state === 'enabled') rows = await api.setExtensionEnabled(e.id, false);
      rows = await api.uninstallExtension(e.id);
      setList(rows);
      if (themePack?.id === e.id) clearThemePack();
      setPendingDelete(null);
      showToast(t('extensions.uninstallDone', { name: e.name }), 'ok');
    } catch (err) {
      const { text, detail } = friendlyError(err);
      showToast(text, 'err', undefined, detail);
      load();
    } finally {
      setBusy(null);
    }
  };

  /** Card 13: read a package's own log. Read-only and cheap, so a click is
   *  the whole interaction — no spinner, no second dialog. */
  const showLogs = async (id: string) => {
    try {
      const lines = await api.extLogs(id);
      setLogsFor((m) => ({ ...m, [id]: lines }));
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  /** Card 19: read back what the host did for this package. */
  const showAudit = async (id: string) => {
    try {
      const lines = await api.extensionAudit(id, 8);
      setAuditFor((m) => ({ ...m, [id]: lines }));
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  /**
   * Card 7: the door. The backend validates the archive (names, types, sizes,
   * manifest) before anything is written; this handler owns the two questions
   * a host cannot answer alone — which file, and "replace the old copy?".
   */
  const install = async () => {
    const picked = await open({
      multiple: false,
      filters: [{ name: 'C-Chat extension', extensions: ['zip'] }],
    });
    if (typeof picked !== 'string') return;
    setBusy('install');
    try {
      setList(await api.installExtensionZip(picked, false));
      showToast(t('extensions.installDone'), 'ok');
    } catch (e) {
      const message = String(e);
      const existing = /ALREADY_INSTALLED: `([^`]+)`/.exec(message)?.[1];
      if (existing) {
        const go = await confirm(t('extensions.alreadyInstalledBody', { id: existing }), {
          title: t('extensions.alreadyInstalledTitle'),
        });
        if (go) {
          try {
            const next = await api.installExtensionZip(picked, true);
            setList(next);
            const hasNewAsk = next.some((e) =>
              e.permissions.some((p) => p.state === 'ask'),
            );
            showToast(
              hasNewAsk ? t('extensions.newPermsUpgrade') : t('extensions.installDone'),
              'ok',
              hasNewAsk ? 6000 : undefined,
            );
          } catch (e2) {
            showToast(String(e2), 'err');
          }
        }
      } else {
        showToast(message, 'err');
      }
    } finally {
      setBusy(null);
    }
  };

  const openExtensionFolder = async () => {
    try {
      await openPath(await api.extensionsDir());
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  return (
    <div>
      <div className="flex items-center justify-between mb-2">
        <h3 className="text-sm font-medium">{t('extensions.title')}</h3>
        <div className="flex items-center gap-1">
          <button
            className="btn-primary text-[11px] px-2 py-1"
            onClick={install}
            disabled={busy === 'install'}
          >
            {busy === 'install' ? t('common.loading') : t('extensions.install')}
          </button>
          <button className="btn-secondary text-[11px] px-2 py-1" onClick={openExtensionFolder}>
            {t('extensions.openFolder')}
          </button>
          <button className="btn-secondary text-[11px] px-2 py-1" onClick={load}>
            {t('extensions.rescan')}
          </button>
        </div>
      </div>

      <p className="text-[11px] text-text-secondary mb-2">{t('extensions.hint')}</p>

      {list.length === 0 && (
        <p className="text-[11px] text-text-secondary">{t('extensions.empty')}</p>
      )}

      <div className="space-y-2">
        {list.map((e) => {
          const waiting = e.permissions.filter((p) => p.state === 'ask').length;
          const preset = matchedPreset(e.permissions);
          const open = detailOpen[e.id] ?? waiting > 0;
          // Card 36: the host's whole ladder, not just this package's asks.
          // Declared rows stay switches; the rest are shown as facts so four
          // asks do not read as "the permission system has four doors".
          const host = e.catalog ?? [];
          const declared = new Set(e.permissions.map((p) => p.name));
          const bands: Array<[string, PermissionRow[], Array<{ name: string; layer: string; risk: string }>]> = [
            ...LAYER_ORDER.map(
              (layer) =>
                [
                  layer as string,
                  e.permissions.filter((p) => (p.layer ?? 'other') === layer),
                  host.filter((c) => c.layer === layer && !declared.has(c.name)),
                ] as [string, PermissionRow[], Array<{ name: string; layer: string; risk: string }>],
            ),
            [
              'other',
              e.permissions.filter((p) => (p.layer ?? 'other') === 'other'),
              [],
            ],
          ];
          const shownBands = bands.filter(
            ([layer, rows, rest]) => layer !== 'other' || rows.length > 0 || rest.length > 0,
          );
          return (
          <div key={e.id} className="rounded-xl border border-black/5 dark:border-white/10 p-3">
            <div className="flex items-start justify-between gap-2">
              <div className="min-w-0">
                <div className="text-xs font-medium truncate">
                  {e.name}
                  <span className="text-text-secondary font-normal"> · {e.version || e.id}</span>
                </div>
                {e.description && (
                  <div className="text-[11px] text-text-secondary mt-0.5">{e.description}</div>
                )}
              </div>
              <button
                className="btn-secondary text-[11px] px-2 py-1 shrink-0"
                onClick={() => toggle(e)}
                disabled={busy === e.id || e.state === 'fault'}
                title={e.state === 'fault' ? t('extensions.faultHint') : undefined}
              >
                {e.state === 'enabled' ? t('extensions.disable') : t('extensions.enable')}
              </button>
            </div>

            <div className={`text-[11px] mt-1 ${STATE_STYLE[e.state] ?? ''}`}>
              {t(`extensions.state_${e.state}`)}
            </div>

            {/* Paperwork, visible where the decision is made. The label comes
                from the manifest, the badge next to it from the file on disk:
                a package cannot claim a license it does not ship. */}
            <div className="mt-1 flex flex-wrap items-center gap-1.5 text-[11px]">
              <span
                className={`px-1.5 py-0.5 rounded ${
                  e.license_file
                    ? 'bg-black/5 dark:bg-white/10'
                    : 'bg-amber-500/15 text-amber-700 dark:text-amber-300'
                }`}
                title={e.license_file ? t('extensions.licenseFileOk') : t('extensions.licenseFileMissing')}
              >
                {e.license || t('extensions.licenseUndeclared')}
                {e.license && !e.license_file ? t('extensions.licenseFileMissingTag') : ''}
              </span>
              {e.author && <span className="text-text-secondary">· {e.author}</span>}
            </div>

            {e.readme && (
              <details className="mt-1">
                <summary className="text-[10px] text-text-secondary cursor-pointer select-none">
                  {t('extensions.readme')}
                </summary>
                <pre className="mt-1 max-h-40 overflow-auto whitespace-pre-wrap break-words rounded-lg bg-black/5 dark:bg-white/10 p-2 text-[10px] leading-relaxed font-sans">
                  {e.readme}
                </pre>
              </details>
            )}
            {e.fault_note && (
              <div className="text-[11px] text-red-600 dark:text-red-400 mt-0.5 break-words">
                {e.fault_note}
              </div>
            )}

            {e.views.length > 0 && (
              <div className="mt-2">
                <div className="text-[11px] text-text-secondary mb-1">{t('extensions.viewsLabel')}</div>
                <div className="flex flex-wrap gap-1">
                  {e.views.map((v) => (
                    <span
                      key={v.id}
                      className="text-[11px] px-1.5 py-0.5 rounded bg-black/5 dark:bg-white/10"
                      title={v.entry}
                    >
                      {v.title}
                      <span className="text-text-secondary"> · {t(`extensions.container_${v.container}`)}</span>
                    </span>
                  ))}
                </div>
              </div>
            )}

            {(e.rooms?.length ?? 0) > 0 && (
              <div className="mt-2">
                <div className="text-[11px] text-text-secondary mb-1">{t('extensions.roomsLabel')}</div>
                <div className="flex flex-wrap gap-1">
                  {e.rooms!.map((r) => (
                    <span
                      key={r.id}
                      className={`text-[11px] px-1.5 py-0.5 rounded ${
                        r.reachable
                          ? 'bg-black/5 dark:bg-white/10'
                          : 'bg-black/5 dark:bg-white/10 opacity-60'
                      }`}
                      title={r.id}
                    >
                      {r.title}
                      <span className="text-text-secondary"> · {r.seats}{t('extensions.roomSeats')}</span>
                      {!r.reachable && r.blocked && (
                        <span className="text-text-secondary">
                          {' '}· {t(`extensions.room_${r.blocked}`)}
                        </span>
                      )}
                    </span>
                  ))}
                </div>
              </div>
            )}

            {/* Card 19: the ledger, made visible. Every decision the host made
                for this package is already in `plugin_audit` — refusals
                included. Hiding it made the honesty a claim; showing it makes
                the honesty a thing the user can check. */}
            <div className="mt-2">
              <button
                className="btn-chip text-[10px] px-2 py-0.5 text-text-secondary"
                onClick={() => {
                  if (auditFor[e.id]) {
                    setAuditFor((m) => {
                      const next = { ...m };
                      delete next[e.id];
                      return next;
                    });
                  } else {
                    void showAudit(e.id);
                  }
                }}
              >
                {auditFor[e.id] ? t('extensions.auditHide') : t('extensions.auditShow')}
              </button>
              <button
                className="btn-chip ml-1 text-[10px] px-2 py-0.5 text-red-600 dark:text-red-400"
                onClick={async () => {
                  const ok = await confirm(t('extensions.revokeAllConfirm', { name: e.name }), {
                    title: t('extensions.revokeAll'),
                    kind: 'warning',
                  });
                  if (!ok) return;
                  try {
                    setList(await api.extRevokeAll(e.id));
                    if (auditFor[e.id]) void showAudit(e.id);
                    showToast(t('extensions.revokeAllDone'), 'ok');
                  } catch (err) {
                    showToast(String(err), 'err');
                  }
                }}
              >
                {t('extensions.revokeAll')}
              </button>
              {auditFor[e.id] && (
                <div className="mt-1 max-h-40 overflow-auto rounded-lg bg-black/5 dark:bg-white/10 p-2 font-mono text-[10px] leading-relaxed space-y-0.5">
                  {auditFor[e.id]!.length === 0 && (
                    <div className="text-text-secondary">{t('extensions.auditEmpty')}</div>
                  )}
                  {auditFor[e.id]!.map((ln, i) => (
                    <div key={i} className="break-words">
                      <span className="text-text-secondary">{ln.at} </span>
                      <span>{ln.action}</span> {ln.detail}
                    </div>
                  ))}
                </div>
              )}
            </div>

            {e.state === 'enabled' && (
              <div className="mt-2">
                <div className="flex flex-wrap items-center gap-2">
                  <button
                    className="btn-chip text-[10px] px-2 py-0.5 text-text-secondary"
                    onClick={() => {
                      if (logsFor[e.id]) {
                        setLogsFor((m) => {
                          const next = { ...m };
                          delete next[e.id];
                          return next;
                        });
                      } else {
                        void showLogs(e.id);
                      }
                    }}
                  >
                    {logsFor[e.id] ? t('extensions.logHide') : t('extensions.logShow')}
                  </button>
                  {logsFor[e.id] && (
                    <>
                      <button
                        className="btn-chip text-[10px] px-2 py-0.5 text-text-secondary"
                        onClick={() => void showLogs(e.id)}
                      >
                        {t('extensions.logRefresh')}
                      </button>
                      <button
                        className="btn-chip text-[10px] px-2 py-0.5 text-text-secondary"
                        onClick={async () => {
                          await api.extLogsClear(e.id);
                          setLogsFor((m) => ({ ...m, [e.id]: [] }));
                        }}
                      >
                        {t('extensions.logClear')}
                      </button>
                    </>
                  )}
                </div>
                {logsFor[e.id] && (
                  <div className="mt-1 max-h-40 overflow-auto rounded-lg bg-black/5 dark:bg-white/10 p-2 font-mono text-[10px] leading-relaxed space-y-0.5">
                    {logsFor[e.id]!.length === 0 && (
                      <div className="text-text-secondary">{t('extensions.logEmpty')}</div>
                    )}
                    {logsFor[e.id]!.map((ln, i) => (
                      <div key={i} className="break-words">
                        <span className="text-text-secondary">
                          {new Date(ln.at).toLocaleTimeString()}{' '}
                        </span>
                        <span
                          className={
                            ln.level === 'error'
                              ? 'text-red-600 dark:text-red-400'
                              : ln.level === 'warn'
                                ? 'text-amber-600 dark:text-amber-400'
                                : ln.level === 'debug'
                                  ? 'text-text-secondary'
                                  : ''
                          }
                        >
                          [{ln.level}]
                        </span>{' '}
                        {ln.text}
                      </div>
                    ))}
                  </div>
                )}
              </div>
            )}

            {e.logic && (
              <div className="mt-2 flex flex-wrap gap-1 items-center">
                <span className="text-[11px] text-text-secondary">{t('extensions.logicLabel')}</span>
                {e.logic.events.map((ev) => (
                  <span
                    key={ev}
                    className="text-[11px] px-1.5 py-0.5 rounded bg-black/5 dark:bg-white/10"
                    title={e.logic?.entry}
                  >
                    {ev}
                  </span>
                ))}
              </div>
            )}

            {(e.themes?.length ?? 0) > 0 && (
              <div className="mt-2">
                <div className="text-[11px] text-text-secondary mb-1">
                  {t('extensions.themeLabel')}
                </div>
                <div className="flex flex-wrap items-center gap-1.5">
                  {e.themes!.map((th) => {
                    const worn = themePack?.id === e.id && themePack?.packId === th.id;
                    return (
                      <span
                        key={th.id}
                        className={`inline-flex items-center gap-1 rounded ${
                          worn ? 'bg-primary/15 ring-1 ring-primary/40' : ''
                        } ${th.reachable ? '' : 'opacity-60'}`}
                        title={`${th.primary} / ${th.accent}${
                          th.surface ? ` · ${th.surface} / ${th.ink}` : ''
                        }${th.backdrop ? ` · ${th.backdrop}` : ''}`}
                      >
                        <button
                          type="button"
                          disabled={!th.reachable}
                          className="inline-flex items-center gap-1.5 text-[11px] px-1.5 py-0.5 rounded disabled:cursor-default"
                          onClick={() => {
                            if (!th.reachable) return;
                            if (worn) clearThemePack();
                            else setThemePack(themePackFromDeclared(e.id, th));
                          }}
                        >
                          {/* The swatches are the preset's own colours — a
                              caption saying "blue" would be a guess, the dots
                              are not. */}
                          <span
                            className="inline-block w-2.5 h-2.5 rounded-full border border-black/10 dark:border-white/20"
                            style={{ backgroundColor: th.primary }}
                          />
                          <span
                            className="inline-block w-2.5 h-2.5 rounded-full border border-black/10 dark:border-white/20"
                            style={{ backgroundColor: th.accent }}
                          />
                          {th.name}
                          {!th.reachable && th.blocked && (
                            <span className="text-text-secondary">
                              · {t(`extensions.theme_${th.blocked}`)}
                            </span>
                          )}
                        </button>
                        {worn && (
                          <button
                            type="button"
                            className="btn-chip text-[10px] px-2 py-0.5 mr-0.5 text-text-secondary"
                            onClick={clearThemePack}
                          >
                            {t('extensions.themeRemove')}
                          </button>
                        )}
                      </span>
                    );
                  })}
                </div>
              </div>
            )}

            {(e.http?.hosts.length ?? 0) > 0 && (
              <div className="mt-2">
                <div className="text-[11px] text-text-secondary mb-1">
                  {t('extensions.httpLabel')}
                </div>
                <div className="flex flex-wrap gap-1">
                  {e.http!.hosts.map((h) => (
                    <span
                      key={h}
                      className={`text-[11px] px-1.5 py-0.5 rounded font-mono ${
                        e.http!.reachable
                          ? 'bg-black/5 dark:bg-white/10'
                          : 'bg-black/5 dark:bg-white/10 opacity-60'
                      }`}
                    >
                      {h}
                    </span>
                  ))}
                  {!e.http!.reachable && e.http!.blocked && (
                    <span className="text-[10px] text-text-secondary">
                      {t(`extensions.http_${e.http!.blocked}`)}
                    </span>
                  )}
                </div>
              </div>
            )}

            {(e.commands?.length ?? 0) > 0 && (
              <div className="mt-2">
                <div className="text-[11px] text-text-secondary mb-1">
                  {t('extensions.commandsLabel')}
                </div>
                <div className="flex flex-wrap gap-1">
                  {e.commands!.map((c) => (
                    <span
                      key={c.id}
                      className={`text-[11px] px-1.5 py-0.5 rounded ${
                        c.reachable
                          ? 'bg-black/5 dark:bg-white/10'
                          : 'bg-black/5 dark:bg-white/10 opacity-60'
                      }`}
                      title={c.description || c.trigger}
                    >
                      {c.trigger}
                      {c.title && c.title !== c.id && (
                        <span className="text-text-secondary"> · {c.title}</span>
                      )}
                      {!c.reachable && c.blocked && (
                        <span className="text-text-secondary">
                          {' '}· {t(`extensions.command_${c.blocked}`)}
                        </span>
                      )}
                    </span>
                  ))}
                </div>
              </div>
            )}

            <div className="mt-2">
              <div className="flex items-center justify-between gap-2 mb-1">
                <div className="text-[11px] text-text-secondary">
                  {t('extensions.permissionsLabel')}
                  <span className="ml-1.5">
                    {t('extensions.permCount', { n: e.permissions.length })}
                  </span>
                  {waiting > 0 && (
                    <span className="ml-1.5 text-amber-700 dark:text-amber-300">
                      {t('extensions.permWaiting', { n: waiting })}
                    </span>
                  )}
                </div>
              </div>
              {e.permissions.length === 0 && (
                <div className="text-[11px] text-text-secondary">{t('extensions.noPermissions')}</div>
              )}
              {/* Radius first, switches second. Four rungs you can pick in one
                  click, then "自定义" with the same caret the account switcher
                  uses — the switches open inside this card, not in a dialog. */}
              {e.permissions.length > 0 && (
                <div className="flex flex-wrap items-center gap-1 mb-1">
                  {PRESET_LEVELS.map((level) => {
                    const lk = `l${level}`;
                    const on = preset === level;
                    const here = e.permissions.filter(
                      (p) => layerLevel(p.layer) === level,
                    ).length;
                    const hostHere = (e.catalog ?? []).filter(
                      (c) => c.layer === lk,
                    ).length;
                    return (
                      <button
                        key={lk}
                        type="button"
                        data-selected={on}
                        title={
                          here === 0
                            ? t('extensions.presetNoDoor', { level, host: hostHere })
                            : `${t(`extensions.layer.${lk}`)} — ${t(
                                `extensions.layerHint.${lk}`,
                                { defaultValue: '' },
                              )}`
                        }
                        aria-pressed={on}
                        className={`btn-chip text-[10px] px-2 py-0.5 ${
                          on ? 'text-primary' : 'text-text-secondary'
                        } ${here === 0 ? 'opacity-60' : ''}`}
                        disabled={busy === e.id}
                        onClick={() => {
                          // A rung this package never touches is still a rung:
                          // open the layer so the host's doors there are visible
                          // instead of leaving a button that silently does nothing.
                          if (here === 0) {
                            setDetailOpen((m) => ({ ...m, [e.id]: true }));
                            showToast(
                              t('extensions.presetNoDoor', { level, host: hostHere }),
                              'ok',
                            );
                            return;
                          }
                          void applyPreset(e, level);
                        }}
                      >
                        L{level}
                        {here > 0 && (
                          <span className="ml-0.5 opacity-60">{here}</span>
                        )}
                      </button>
                    );
                  })}
                  <span className="mx-1 h-3 w-px bg-black/10 dark:bg-white/15" />
                  <button
                    type="button"
                    data-selected={preset === null}
                    aria-expanded={open}
                    className={`btn-chip text-[10px] px-2 py-0.5 inline-flex items-center gap-1 ${
                      preset === null ? 'text-primary' : 'text-text-secondary'
                    }`}
                    onClick={() => setDetailOpen((m) => ({ ...m, [e.id]: !open }))}
                  >
                    {t('extensions.presetCustom')}
                    <ChevronDown
                      size={12}
                      className={`shrink-0 transition-transform duration-200 ${
                        open ? 'rotate-180 text-primary' : ''
                      }`}
                    />
                  </button>
                </div>
              )}
              {e.permissions.length > 0 && (
                <div className="text-[10px] text-text-secondary mb-1">
                  {preset !== null
                    ? t(`extensions.layerHint.l${preset}`, { defaultValue: '' })
                    : open
                      ? t('extensions.permLegend')
                      : t('extensions.presetCustomHint')}
                  {open && host.length > 0 && (
                    <div className="mt-0.5">
                      {t('extensions.permCatalogNote', {
                        mine: e.permissions.length,
                        host: host.length,
                      })}
                    </div>
                  )}
                </div>
              )}
              <div className="space-y-2">
                {shownBands.map(([layer, rows, hostOnly]) => {
                  const changed = rows.filter((p) => p.state !== p.default_state).length;
                  return (
                    <div key={layer} className="space-y-1.5">
                      {/* The layer is the host's policy, so it gets a title and
                          one plain sentence — not another switch. Both numbers
                          are printed: what this package asks for here, and what
                          the ladder offers at all. Otherwise four rows look
                          like the whole permission system. */}
                      <div className="text-[10px] font-medium text-text-secondary">
                        {t(`extensions.layer.${layer}`)}
                        <span className="ml-1.5 font-normal opacity-70">
                          {t(`extensions.layerHint.${layer}`, { defaultValue: '' })}
                        </span>
                        <span className="ml-1.5 font-normal">
                          {t('extensions.permLayerCounts', {
                            mine: rows.length,
                            host: rows.length + hostOnly.length,
                          })}
                        </span>
                        {!open && rows.length > 0 && (
                          <span className="ml-1.5 font-normal">
                            {t('extensions.permLayerBrief', {
                              n: rows.length,
                              def: t(`extensions.perm_${rows[0].default_state}`),
                            })}
                            {changed > 0 && (
                              <span className="ml-1 text-primary">
                                {t('extensions.permLayerChanged', { n: changed })}
                              </span>
                            )}
                          </span>
                        )}
                      </div>
                      {open &&
                        rows.map((p) => {
                          const rowKey = `${e.id}:${p.name}`;
                          const tuning = tuneOpen[rowKey] ?? false;
                          const label = t(`extensions.permName.${permKey(p.name)}`, {
                            defaultValue: p.name,
                          });
                          return (
                            <div
                              key={p.name}
                              className="-mx-1.5 rounded-lg px-1.5 py-1 transition-colors hover:bg-black/[0.03] dark:hover:bg-white/[0.04]"
                            >
                              <div className="flex items-center justify-between gap-2">
                                <div className="min-w-0 text-[11px]">
                                  <span className="truncate">{label}</span>
                                  <span className={`ml-1.5 ${RISK_STYLE[p.risk] ?? ''}`}>
                                    {t(`extensions.risk_${p.risk}`)}
                                  </span>
                                  {p.state === p.default_state && (
                                    <span className="ml-1.5 text-[10px] text-text-secondary opacity-70">
                                      {t('extensions.permDefault')}
                                    </span>
                                  )}
                                  {p.dev_override && (
                                    <span className="ml-1.5 text-[10px] text-amber-600 dark:text-amber-400">
                                      {t('extensions.permDevOverride')}
                                    </span>
                                  )}
                                </div>
                                {/* One dot, its colour is the answer. */}
                                <button
                                  type="button"
                                  data-tone={p.state}
                                  title={`${label} — ${t(`extensions.perm_${p.state}`)}`}
                                  aria-label={`${label}: ${t(`extensions.perm_${p.state}`)}`}
                                  aria-expanded={tuning}
                                  className={`shrink-0 w-2.5 h-2.5 rounded-full transition-transform hover:scale-125 ${
                                    STATE_DOT[p.state] ?? STATE_DOT.deny
                                  }`}
                                  onClick={() =>
                                    setTuneOpen((m) => ({ ...m, [rowKey]: !tuning }))
                                  }
                                  disabled={busy === e.id}
                                />
                              </div>
                              {tuning && (
                                <div className="flex gap-1 mt-1.5">
                                  {choicesFor(p).map((s) => (
                                    <button
                                      key={s}
                                      data-selected={p.state === s}
                                      data-tone={p.state === s ? s : undefined}
                                      className={`btn-chip text-[11px] px-2 py-1 ${
                                        p.state === s ? STATE_TONE[s] : 'text-text-secondary'
                                      }`}
                                      onClick={() => choosePerm(e, p, s)}
                                      disabled={busy === e.id || p.state === s}
                                      title={
                                        s === 'ask'
                                          ? t('extensions.permAskHint')
                                          : s === 'restricted'
                                            ? t('extensions.permRestrictedHint')
                                            : undefined
                                      }
                                    >
                                      {t(`extensions.perm_${s}`)}
                                    </button>
                                  ))}
                                </div>
                              )}
                              {/* 卡 E：圈。只在能圈的门上、只在用户正在调它或它
                                  已经是受限时出现——平时不占地方。 */}
                              {p.can_restrict && (tuning || p.state === 'restricted') && (
                                <div className="mt-1.5 rounded-lg bg-black/[0.04] dark:bg-white/[0.06] p-2">
                                  <div className="text-[10px] text-text-secondary mb-1">
                                    {t('extensions.scopeLabel')}
                                  </div>
                                  <div className="flex flex-wrap gap-1">
                                    {candidatesFor(e, p).map((c) => {
                                      const on = (p.scopes ?? []).includes(c.value);
                                      return (
                                        <button
                                          key={c.value}
                                          className={`btn-chip text-[10px] px-1.5 py-0.5 max-w-[14rem] truncate ${
                                            on ? 'text-primary' : 'text-text-secondary'
                                          }`}
                                          title={c.value}
                                          disabled={busy === e.id}
                                          onClick={() => toggleScope(e, p, c.value, !on)}
                                        >
                                          {on ? '✓ ' : ''}
                                          {c.label}
                                        </button>
                                      );
                                    })}
                                    {candidatesFor(e, p).length === 0 && (
                                      <span className="text-[10px] text-text-secondary">
                                        {t('extensions.scopeEmpty')}
                                      </span>
                                    )}
                                  </div>
                                </div>
                              )}
                              {/* What the switch actually does, in one line. */}
                              <div className="text-[10px] text-text-secondary">
                                {t(`extensions.permDesc.${permKey(p.name)}`, {
                                  defaultValue: t(`extensions.permDescGeneric`, { name: p.name }),
                                })}
                                {!p.each_time && (
                                  <span className="ml-1 opacity-70">
                                    {t('extensions.permBinaryHint')}
                                  </span>
                                )}
                              </div>
                            </div>
                          );
                        })}
                      {open &&
                        hostOnly.map((c) => {
                          const label = t(`extensions.permName.${permKey(c.name)}`, {
                            defaultValue: c.name,
                          });
                          return (
                            <div
                              key={c.name}
                              className="-mx-1.5 rounded-lg px-1.5 py-1 opacity-60"
                            >
                              <div className="flex items-center justify-between gap-2">
                                <div className="min-w-0 text-[11px]">
                                  <span className="truncate">{label}</span>
                                  <span className={`ml-1.5 ${RISK_STYLE[c.risk] ?? ''}`}>
                                    {t(`extensions.risk_${c.risk}`)}
                                  </span>
                                  <span className="ml-1.5 text-[10px] text-text-secondary">
                                    {t('extensions.permUndeclared')}
                                  </span>
                                </div>
                                {/* Hollow dot: the host has this door, this
                                    package did not ask for it. */}
                                <span
                                  className="shrink-0 w-2.5 h-2.5 rounded-full border border-black/25 dark:border-white/30"
                                  title={t('extensions.permUndeclaredHint')}
                                />
                              </div>
                              <div className="text-[10px] text-text-secondary">
                                {t(`extensions.permDesc.${permKey(c.name)}`, {
                                  defaultValue: t(`extensions.permDescGeneric`, { name: c.name }),
                                })}
                              </div>
                            </div>
                          );
                        })}
                    </div>
                  );
                })}
              </div>
            </div>

            {/* Card 25/26: folders, but only when a door that needs them is on. */}
            {(e.permissions.some(
              (p) => p.name === 'files:read:common' && p.state === 'allow',
            ) ||
              e.permissions.some(
                (p) => p.name === 'files:write:common' && p.state === 'allow',
              )) && (
              <FolderGrants
                extId={e.id}
                canWrite={e.permissions.some(
                  (p) => p.name === 'files:write:common' && p.state === 'allow',
                )}
              />
            )}

            {/* Card 30: reading the clipboard needs a fresh yes, every time. */}
            {e.permissions.some(
              (p) => p.name === 'clipboard:read' && p.state === 'allow',
            ) && <ClipboardGrant extId={e.id} />}

            {/* Card 17: the way out. Quiet until asked for, two clicks wide,
                and it says out loud what "uninstall" deletes. */}
            <div className="mt-2 pt-2 border-t border-black/5 dark:border-white/10 flex items-center justify-end gap-1">
              {pendingDelete === e.id ? (
                <>
                  <span className="text-[10px] text-text-secondary mr-auto">
                    {t('extensions.uninstallWhat')}
                  </span>
                  <button
                    className="btn-chip text-[10px] px-2 py-0.5 text-red-600 dark:text-red-400"
                    onClick={() => void uninstall(e)}
                    disabled={busy === e.id}
                  >
                    {t('extensions.uninstallConfirm')}
                  </button>
                  <button
                    className="btn-chip text-[10px] px-2 py-0.5 text-text-secondary"
                    onClick={() => setPendingDelete(null)}
                  >
                    {t('common.cancel')}
                  </button>
                </>
              ) : (
                <button
                  className="text-[10px] text-text-secondary hover:text-red-600 dark:hover:text-red-400 px-1"
                  onClick={() => setPendingDelete(e.id)}
                  disabled={busy === e.id}
                >
                  {t('extensions.uninstall')}
                </button>
              )}
            </div>
          </div>
          );
        })}
      </div>
    </div>
  );
}
