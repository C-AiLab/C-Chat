// Settings modal: language, dark mode, avatar change, relay server, about

import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { getVersion } from '@tauri-apps/api/app';
import { confirm, open, save } from '@tauri-apps/plugin-dialog';
import { readFile } from '@tauri-apps/plugin-fs';
import { openUrl } from '@tauri-apps/plugin-opener';
import { api } from '../lib/api';
import { notify } from '../lib/notify';
import { useScrimClose } from '../lib/scrim';
import { useAppStore, type ThemeColor } from '../stores/appStore';
import Avatar from './Avatar';
import PixelArtEditor from './PixelArtEditor';
import ConfigPortability, { collectUiPrefs } from './ConfigPortability';
import ExtensionsSection from './ExtensionsSection';
import ExtensionFrame from './ExtensionFrame';
import LaunchPrograms from './LaunchPrograms';
import type { AssistantActionRow, ExtensionInfo, ExtensionViewInfo, FriendRow } from '../lib/api';
import pkg from '../../package.json';

/** Gitee repository — opened with the system browser via the opener plugin
 *  (opener:default already allows https:// URLs). */
const REPO_URL = 'https://gitee.com/C-Space-AI-Project-Lab/c-chat';

/** Theme swatches — hexes mirror the CSS variable values in globals.css. */
const THEME_SWATCHES: { id: ThemeColor; hex: string }[] = [
  { id: 'blue', hex: '#3b82f6' },
  { id: 'purple', hex: '#a855f7' },
  { id: 'green', hex: '#16a34a' },
  { id: 'gray', hex: '#64748b' },
];

function resizeToDataUrl(dataUrl: string, size = 128): Promise<string> {
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = () => {
      const canvas = document.createElement('canvas');
      canvas.width = size;
      canvas.height = size;
      const ctx = canvas.getContext('2d')!;
      ctx.drawImage(img, 0, 0, size, size);
      resolve(canvas.toDataURL('image/png'));
    };
    img.src = dataUrl;
  });
}

export default function SettingsModal() {
  const { t, i18n } = useTranslation();
  const open_ = useAppStore((s) => s.settingsOpen);
  const setOpen = useAppStore((s) => s.setSettingsOpen);
  const profile = useAppStore((s) => s.profile);
  const setProfile = useAppStore((s) => s.setProfile);
  const darkMode = useAppStore((s) => s.darkMode);
  const toggleDarkMode = useAppStore((s) => s.toggleDarkMode);
  const themeColor = useAppStore((s) => s.themeColor);
  const setThemeColor = useAppStore((s) => s.setThemeColor);
  const notifyContent = useAppStore((s) => s.notifyContent);
  const toggleNotifyContent = useAppStore((s) => s.toggleNotifyContent);
  const devMode = useAppStore((s) => s.devMode);
  const toggleDevMode = useAppStore((s) => s.toggleDevMode);
  const showToast = useAppStore((s) => s.showToast);
const settingsSection = useAppStore((s) => s.settingsSection);

  // Turning developer mode ON is the one thing that needs an explicit
  // confirmation; turning it off restores everything and needs none.
  const onToggleDevMode = async () => {
    if (!devMode) {
      const go = await confirm(t('settings.devModeConfirm'), {
        title: t('settings.devMode'),
      });
      if (!go) return;
    }
    await toggleDevMode();
  };

  // 点空白处关掉，但拖选文字不算 —— 在设置里选一段话不该把人送回主界面。
  const scrim = useScrimClose(() => setOpen(false));

  const [tab, setTab] = useState<'pixel' | 'upload'>('pixel');
  const [pixel, setPixel] = useState<string>('');
  const [relay, setRelay] = useState('');
  const [privacyMode, setPrivacyMode] = useState(false);
  /** 卡 F：关窗收进托盘，而不是退出。默认关，和后端的缺省一致。 */
  const [reside, setReside] = useState(false);
  const [autoBackup, setAutoBackup] = useState(false);
  const [updateBusy, setUpdateBusy] = useState(false);
  const [updateMsg, setUpdateMsg] = useState('');
  /** 卡 F 修正：插件的"建议"，只显示，不写入。一个包一条，多个包合成一行。 */
  const [suggestions, setSuggestions] = useState<
    { name: string; reason: string }[]
  >([]);
  /** 多包建议时默认折起来：一行计数，点开才看是谁在说话。 */
  const [suggestOpen, setSuggestOpen] = useState(false);
  /** 卡 G：包贡献到设置页的整块内容。门没开、包没开，这里就不会有东西。 */
  const [sections, setSections] = useState<
    { ext: ExtensionInfo; title: string; view: ExtensionViewInfo }[]
  >([]);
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

  // 卡 C：助手模型配置。key 只在"用户这次要改"的时候才进 React state，
  // 读回来的永远只有 has_key —— 后端不回传 key，前端也就没机会把它打日志。
  const [aiBaseUrl, setAiBaseUrl] = useState('');
  const [aiModel, setAiModel] = useState('');
  const [aiKey, setAiKey] = useState('');
  const [aiHasKey, setAiHasKey] = useState(false);
  const [aiBusy, setAiBusy] = useState(false);
  // 「去完成设置」跳过来时，滚动到模型配置并高亮，光标直接落在接口地址上。
  const aiSectionRef = useRef<HTMLDivElement>(null);
  const aiBaseRef = useRef<HTMLInputElement>(null);
  const [aiHighlight, setAiHighlight] = useState(false);
  // 卡 H：代发白名单。空数组 = 谁都不许，界面上要说清楚这件事，别让它
  // 看起来像"还没加载完"。
  const [sendTo, setSendTo] = useState<string[]>([]);
  const [sendFriends, setSendFriends] = useState<FriendRow[]>([]);
  const [sendActions, setSendActions] = useState<AssistantActionRow[]>([]);
  const [sendBusy, setSendBusy] = useState(false);

  const [backupPw, setBackupPw] = useState('');
  const [backupBusy, setBackupBusy] = useState(false);
  // Card 1: optionally carry the environment (.ccconfig) inside the backup.
  const [backupIncludeEnv, setBackupIncludeEnv] = useState(false);
  // Runtime app version: prefer the Tauri app version (tauri.conf.json, kept
  // in sync with package.json by the build); package.json is the fallback
  // when getVersion() is unavailable (plain browser preview).
  const [version, setVersion] = useState(pkg.version);
  // (The "plugins" section — the extension permission center — was removed
  // with the plugin subsystem: settings now has a single general page,
  // docs/PLUGIN_EXCISION.md.)

  useEffect(() => {
    if (open_ && profile) {
      setTab(profile.avatar_type === 'image' ? 'upload' : 'pixel');
      setPixel(profile.avatar_type === 'pixel' ? profile.avatar_data : '');
      getVersion()
        .then((v) => {
          if (v) setVersion(v);
        })
        .catch(() => {});
      Promise.all([
        api.getSetting('privacy_mode'),
        api.getSetting('relay_addr'),
        api.getSetting('close_to_tray'),
        api.getSetting('auto_backup_local'),
      ])
        .then(([privacy, addr, tray, autoBk]) => {
          setPrivacyMode(privacy === '1');
          setRelay(addr ?? '');
          // 只有明确的 '1' / 'true' 算驻留，和后端 `tray::enabled` 同一口径。
          setReside(tray === '1' || tray === 'true');
          setAutoBackup(autoBk === '1');
        })
        .catch(() => {});
      api
        .listExtensions()
        .then((list) => {
          setSections(
            list.flatMap((e) =>
              (e.contributions ?? [])
                .filter((c) => c.slot === 'settings.section' && c.reachable)
                .flatMap((c) => {
                  const view = e.views.find((v) => v.id === c.view);
                  return view ? [{ ext: e, title: c.title || view.title, view }] : [];
                }),
            ),
          );
        })
        .catch(() => setSections([]));
      // 建议与贡献点是两回事：一个说的是"往这儿放块界面"，一个说的是
      // "宿主最好开着常驻"。后者只在设置页印一行字，绝不替用户拨开关。
      api
        .listExtensions()
        .then((list) => {
          setSuggestions(
            list
              .filter((e) => e.state === 'enabled')
              .flatMap((e) =>
                (e.recommendations ?? [])
                  .filter((r) => r.key === 'close_to_tray')
                  .map((r) => ({ name: e.name, reason: r.reason })),
              ),
          );
        })
        .catch(() => setSuggestions([]));
      api
        .getAssistantConfig()
        .then((cfg) => {
          setAiBaseUrl(cfg.base_url);
          setAiModel(cfg.model);
          setAiHasKey(cfg.has_key);
          setAiKey('');
        })
        .catch(() => {});
      api
        .getFriends()
        .then(setSendFriends)
        .catch(() => setSendFriends([]));
      api
        .getAssistantRecipients()
        .then(setSendTo)
        .catch(() => setSendTo([]));
      api
        .getAssistantActions(10)
        .then(setSendActions)
        .catch(() => setSendActions([]));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open_]);

  // 从助手引导卡片点「去完成设置」进来：滚到模型配置区并高亮几秒。
  useEffect(() => {
    if (!open_ || settingsSection !== 'assistant' || !profile) return;
    let off = 0;
    const timer = window.setTimeout(() => {
      aiSectionRef.current?.scrollIntoView({ block: 'center', behavior: 'smooth' });
      aiBaseRef.current?.focus({ preventScroll: true });
      setAiHighlight(true);
      off = window.setTimeout(() => setAiHighlight(false), 1800);
    }, 150);
    return () => {
      window.clearTimeout(timer);
      window.clearTimeout(off);
    };
  }, [open_, settingsSection, profile]);

  // 这三个输入框的 Ctrl+V 由宿主自己读剪贴板，而不是交给 WebView。
  // 原因很具体：WebView 的粘贴偶尔会交出一份旧快照，于是"刚复制的 URL"
  // 粘出来是"上一个复制的 API key"。自己读，至少读的是此刻剪贴板里的字。
  const pasteInto =
    (setter: (v: string) => void) => async (e: React.ClipboardEvent<HTMLInputElement>) => {
      e.preventDefault();
      const el = e.currentTarget;
      const start = el.selectionStart ?? el.value.length;
      const end = el.selectionEnd ?? start;
      try {
        const text = await api.readClipboard();
        setter(el.value.slice(0, start) + text + el.value.slice(end));
        requestAnimationFrame(() => {
          const caret = start + text.length;
          el.setSelectionRange(caret, caret);
        });
      } catch (err) {
        showToast(String(err), 'err');
      }
    };

  const saveAssistant = async () => {
    setAiBusy(true);
    try {
      // `null` = 保留原 key（用户这次没打算改它）；只有真敲了东西才覆盖。
      // 想清空走旁边的「清除 key」，避免"保存一下地址"顺手把 key 抹掉。
      await api.setAssistantConfig(aiBaseUrl.trim(), aiModel.trim(), aiKey.trim() || null);
      const cfg = await api.getAssistantConfig();
      setAiHasKey(cfg.has_key);
      setAiKey('');
      showToast(t('settings.saved'), 'ok');
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setAiBusy(false);
    }
  };

  // 勾选即保存：这里没有"保存"按钮，是因为白名单是权限而不是表单——
  // 让用户勾完还要记得点保存，等于给权限留了一个"看起来没开"的坑。
  const toggleRecipient = async (peer: string) => {
    const next = sendTo.includes(peer) ? sendTo.filter((p) => p !== peer) : [...sendTo, peer];
    setSendBusy(true);
    try {
      // 用后端返回的清洗结果覆盖本地：它去掉了助手自己、去掉重复，前端不该
      // 假设"我提交的就是存下的"。
      setSendTo(await api.setAssistantRecipients(next));
      setSendActions(await api.getAssistantActions(10));
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setSendBusy(false);
    }
  };

  const testAssistant = async () => {
    setAiBusy(true);
    try {
      const result = await api.testAssistantConnection();
      showToast(result, 'ok');
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setAiBusy(false);
    }
  };

  const clearAssistantKey = async () => {
    try {
      await api.clearAssistantKey();
      setAiHasKey(false);
      setAiKey('');
      showToast(t('settings.saved'), 'ok');
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  if (!open_ || !profile) return null;

  const changeLanguage = (lang: string) => {
    i18n.changeLanguage(lang);
    useAppStore.getState().setLanguage(lang);
  };

  const saveAvatar = async (type: string, data: string) => {
    try {
      const updated = await api.updateAvatar(type, data);
      setProfile(updated);
      showToast(t('settings.saved'), 'ok');
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const uploadImage = async () => {
    const selected = await open({
      multiple: false,
      filters: [{ name: 'images', extensions: ['png', 'jpg', 'jpeg', 'webp', 'bmp'] }],
    });
    if (!selected || typeof selected !== 'string') return;
    try {
      const bytes = await readFile(selected);
      const ext = selected.split('.').pop()?.toLowerCase() ?? 'png';
      const mime = ext === 'jpg' || ext === 'jpeg' ? 'image/jpeg' : `image/${ext}`;
      let binary = '';
      const chunk = 0x8000;
      for (let i = 0; i < bytes.length; i += chunk) {
        binary += String.fromCharCode(...bytes.slice(i, i + chunk));
      }
      const dataUrl = await resizeToDataUrl(`data:${mime};base64,${btoa(binary)}`);
      await saveAvatar('image', dataUrl);
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const copyPeerId = async () => {
    try {
      await api.copyText(profile.peer_id);
      showToast(t('common.copied'), 'ok');
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const checkForUpdate = async () => {
    if (updateBusy) return;
    setUpdateBusy(true);
    setUpdateMsg('');
    try {
      const info = await useAppStore.getState().checkUpdate();
      if (!info) {
        setUpdateMsg(t('settings.updateCheckFailed'));
      } else if (info.has_update) {
        setUpdateMsg(t('settings.updateAvailable', { version: info.latest }));
        showToast(t('settings.updateAvailableToast', { version: info.latest }), 'ok', 5000);
        if (info.url) openUrl(info.url).catch(() => {});
      } else {
        setUpdateMsg(t('settings.upToDate', { version: info.current }));
      }
    } finally {
      setUpdateBusy(false);
    }
  };

  const toggleAutoBackup = async () => {
    const next = !autoBackup;
    setAutoBackup(next);
    try {
      await api.setSetting('auto_backup_local', next ? '1' : '0');
      if (next) {
        const path = await api.backupLocalNow();
        showToast(t('settings.autoBackupOn', { path }), 'ok', 5000);
      }
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const backupNow = async () => {
    try {
      const path = await api.backupLocalNow();
      showToast(t('settings.autoBackupOn', { path }), 'ok', 5000);
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const testNotification = async () => {
    await notify(t('app.name'), t('settings.testNotifyBody'));
    showToast(t('settings.testNotifySent'), 'ok');
  };

  const exportBackup = async () => {
    if (!backupPw || backupBusy) return;
    const selected = await save({
      title: t('backup.saveDialogTitle'),
      defaultPath: 'cchat-backup',
      filters: [{ name: 'C-Chat backup', extensions: ['ccdata'] }],
    });
    if (!selected) return;
    setBackupBusy(true);
    try {
      await api.exportBackup(
        selected,
        backupPw,
        backupIncludeEnv,
        backupIncludeEnv ? collectUiPrefs() : '{}',
      );
      showToast(t('backup.exported'), 'ok');
      setBackupPw('');
    } catch (e) {
      const msg = String(e);
      showToast(msg.includes('wrong') ? t('backup.wrongPassword') : msg, 'err');
    } finally {
      setBackupBusy(false);
    }
  };

  const currentLang = i18n.resolvedLanguage ?? 'en-US';

  const togglePrivacyMode = () => {
    const next = !privacyMode;
    setPrivacyMode(next);
    api
      .setSetting('privacy_mode', next ? '1' : '0')
      .catch((e) => showToast(String(e), 'err'));
  };

  const toggleReside = () => {
    const next = !reside;
    setReside(next);
    api.setCloseToTray(next).catch((e) => showToast(String(e), 'err'));
  };

  const saveRelay = () => {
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
  };

  return (
    <div
      className="scrim fixed inset-0 bg-black/40 backdrop-blur-sm flex items-center justify-center p-4 z-40"
      {...scrim}
    >
      <div
        className="card w-full max-w-md max-h-[85vh] overflow-y-auto"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="px-6 py-4 border-b flex items-center justify-between">
          <h2 className="text-lg font-semibold">{t('settings.title')}</h2>
          <button
            aria-label={t('common.close')}
            className="w-8 h-8 rounded-lg hover:bg-surface-alt flex items-center justify-center transition-colors"
            onClick={() => setOpen(false)}
          >
            ✕
          </button>
        </div>

        {/* (The section navigation — general vs the plugins & extensions
            center — was removed with the plugin subsystem.) */}

        <div className="p-6 space-y-6">
          {/* Profile */}
          <div className="flex items-center gap-3">
            <Avatar type={profile.avatar_type} data={profile.avatar_data} name={profile.username} size={48} />
            <div className="min-w-0 flex-1">
              <div className="font-semibold">{profile.username}</div>
              <button
                className="text-xs text-primary hover:underline font-mono truncate block max-w-full"
                onClick={copyPeerId}
                title={profile.peer_id}
              >
                {profile.peer_id.slice(0, 20)}… ⧉
              </button>
            </div>
          </div>

          {/* Language */}
          <div>
            <h3 className="text-sm font-medium mb-2">{t('settings.language')}</h3>
            <div className="grid grid-cols-2 gap-1.5">
              <button
                className={`btn-secondary text-sm ${currentLang.startsWith('zh') ? '!bg-primary/10 !border-primary' : ''}`}
                onClick={() => changeLanguage('zh-CN')}
              >
                {t('settings.languageZh')}
              </button>
              <button
                className={`btn-secondary text-sm ${currentLang.startsWith('en') ? '!bg-primary/10 !border-primary' : ''}`}
                onClick={() => changeLanguage('en-US')}
              >
                {t('settings.languageEn')}
              </button>
            </div>
          </div>

          {/* Local assistant: model endpoint (卡 C) */}
          <div
            ref={aiSectionRef}
            className={`rounded-xl transition-all ${
              aiHighlight ? 'ring-2 ring-primary ring-offset-4 ring-offset-transparent' : ''
            }`}
          >
            <h3 className="text-sm font-medium mb-1">{t('assistant.modelSection')}</h3>
            <p className="text-[11px] text-text-secondary mb-2">{t('assistant.modelHint')}</p>
            <div className="space-y-2">
              <input
                ref={aiBaseRef}
                className="input-field text-xs w-full"
                value={aiBaseUrl}
                onChange={(e) => setAiBaseUrl(e.target.value)}
                onPaste={pasteInto(setAiBaseUrl)}
                placeholder={t('assistant.baseUrlPlaceholder')}
                spellCheck={false}
              />
              <input
                className="input-field text-xs w-full"
                value={aiModel}
                onChange={(e) => setAiModel(e.target.value)}
                onPaste={pasteInto(setAiModel)}
                placeholder={t('assistant.modelPlaceholder')}
                spellCheck={false}
              />
              <input
                className="input-field text-xs w-full"
                type="password"
                autoComplete="off"
                value={aiKey}
                onChange={(e) => setAiKey(e.target.value)}
                onPaste={pasteInto(setAiKey)}
                placeholder={aiHasKey ? t('assistant.keySaved') : t('assistant.keyPlaceholder')}
                spellCheck={false}
              />
              <div className="flex gap-2 pt-1">
                <button className="btn-secondary text-xs" disabled={aiBusy} onClick={saveAssistant}>
                  {t('settings.save')}
                </button>
                {aiHasKey && (
                  <button className="btn-secondary text-xs" onClick={clearAssistantKey}>
                    {t('assistant.clearKey')}
                  </button>
                )}
                <button
                  className="btn-secondary text-xs"
                  disabled={aiBusy || !aiHasKey}
                  onClick={testAssistant}
                >
                  {aiBusy ? t('assistant.testing') : t('assistant.test')}
                </button>
              </div>
              <p className="text-[11px] text-text-secondary">{t('assistant.contextHint')}</p>
            </div>
          </div>

          {/* 卡 H：代发白名单 + 审计 */}
          <div>
            <h3 className="text-sm font-medium mb-1">{t('assistant.sendSection')}</h3>
            <p className="text-[11px] text-text-secondary mb-2">{t('assistant.sendHint')}</p>
            {sendTo.length === 0 && (
              <p className="text-[11px] text-amber-600 dark:text-amber-400 mb-2">
                {t('assistant.sendNobody')}
              </p>
            )}
            <div className="space-y-1">
              {sendFriends.filter((f) => f.kind !== 'assistant' && f.is_accepted).length === 0 && (
                <p className="text-[11px] text-text-secondary">{t('assistant.sendEmpty')}</p>
              )}
              {sendFriends
                .filter((f) => f.kind !== 'assistant' && f.is_accepted)
                .map((f) => {
                  const checked = sendTo.includes(f.peer_id);
                  return (
                    <label
                      key={f.peer_id}
                      className="flex items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-surface-hover cursor-pointer"
                    >
                      <input
                        type="checkbox"
                        className="accent-primary"
                        checked={checked}
                        disabled={sendBusy}
                        onChange={() => toggleRecipient(f.peer_id)}
                      />
                      <span className="text-xs truncate">{f.username || f.peer_id.slice(0, 8)}</span>
                    </label>
                  );
                })}
            </div>
            <div className="mt-3">
              <h4 className="text-xs font-medium mb-1">{t('assistant.sendRecent')}</h4>
              {sendActions.length === 0 ? (
                <p className="text-[11px] text-text-secondary">{t('assistant.sendNoRecent')}</p>
              ) : (
                <ul className="space-y-0.5">
                  {sendActions.map((a) => (
                    <li
                      key={`${a.at}-${a.msg_id}`}
                      className="text-[11px] text-text-secondary truncate"
                    >
                      <span className="text-text-primary">
                        {a.peer_name || a.peer_id.slice(0, 8)}
                      </span>
                      {' · '}
                      {a.summary}
                      {' · '}
                      {new Date(a.at).toLocaleString()}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>

          {/* 卡 K：外部程序（宿主动词，插件没有入口） */}
          <LaunchPrograms />

          {/* 卡 F：后台常驻 */}
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0">
              <h3 className="text-sm font-medium">{t('settings.reside')}</h3>
              <p className="text-[11px] text-text-secondary mt-0.5">
                {t('settings.resideHint')}
              </p>
            </div>
            <button
              className={`w-11 h-6 mt-0.5 rounded-full transition-colors relative shrink-0 ${
                reside ? 'bg-primary' : 'bg-border'
              }`}
              role="switch"
              aria-checked={reside}
              onClick={toggleReside}
            >
              <span
                className={`absolute top-0.5 w-5 h-5 rounded-full bg-white shadow transition-all ${
                  reside ? 'left-[22px]' : 'left-0.5'
                }`}
              />
            </button>
          </div>
          {/* 建议行：一个包就点名道姓说清理由；多个包先给个数，点开再看到底是谁
              在劝、劝的理由。开关就在上面，按钮等于用户自己拨一下 —— 它不是
              安装流程的一部分，也不弹窗。 */}
          {suggestions.length > 0 && (
            <div className="-mt-1 ml-0 text-[11px] text-text-secondary">
              <div className="flex items-center gap-2 flex-wrap">
                {suggestions.length === 1 ? (
                  <span className="truncate">
                    {t('settings.resideSuggestOne', {
                      name: suggestions[0].name,
                      reason: suggestions[0].reason,
                    })}
                  </span>
                ) : (
                  <button
                    className="flex items-center gap-1 hover:text-text-primary transition-colors"
                    aria-expanded={suggestOpen}
                    onClick={() => setSuggestOpen((v) => !v)}
                  >
                    <span>{t('settings.resideSuggestMany', { count: suggestions.length })}</span>
                    <span className="text-[9px] opacity-70">{suggestOpen ? '▾' : '▸'}</span>
                  </button>
                )}
                {!reside && (
                  <button className="btn-chip text-[10px] !px-2 !py-0.5" onClick={toggleReside}>
                    {t('settings.resideSuggestTurnOn')}
                  </button>
                )}
              </div>
              {suggestions.length > 1 && suggestOpen && (
                <ul className="mt-1 space-y-0.5 pl-1">
                  {suggestions.map((s) => (
                    <li key={s.name} className="flex gap-1.5">
                      <span className="text-text-primary shrink-0">{s.name}</span>
                      <span className="truncate">{s.reason}</span>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}

          {/* Dark mode */}
          <div className="flex items-center justify-between">
            <h3 className="text-sm font-medium">{t('settings.darkMode')}</h3>
            <button
              aria-label={t('settings.darkMode')}
              className={`w-11 h-6 rounded-full transition-colors relative ${darkMode ? 'bg-primary' : 'bg-border'}`}
              onClick={toggleDarkMode}
            >
              <span
                className={`absolute top-0.5 w-5 h-5 rounded-full bg-white shadow transition-all ${
                  darkMode ? 'left-[22px]' : 'left-0.5'
                }`}
              />
            </button>
          </div>

          {/* Appearance: theme color + material */}
          <div>
            <h3 className="text-sm font-medium mb-2.5">{t('settings.appearance')}</h3>

            {/* Theme color swatches */}
            <div className="flex items-center gap-3 mb-3">
              <span className="text-xs text-text-secondary shrink-0">{t('settings.themeColor')}</span>
              <div className="flex gap-2.5">
                {THEME_SWATCHES.map(({ id, hex }) => {
                  const selected = themeColor === id;
                  return (
                    <button
                      key={id}
                      className="w-7 h-7 rounded-full transition-transform hover:scale-110"
                      style={{
                        backgroundColor: hex,
                        boxShadow: selected
                          ? `0 0 0 2px rgb(var(--color-surface)), 0 0 0 4px ${hex}`
                          : undefined,
                      }}
                      onClick={() => setThemeColor(id)}
                      title={t(`settings.theme_${id}`)}
                      aria-label={t(`settings.theme_${id}`)}
                      aria-pressed={selected}
                    />
                  );
                })}
              </div>
            </div>

            {/* Material: no switch. The solid base layer and the glass
                floating layer are both always on (globals.css owns the
                recipe), so there is nothing here to toggle. */}
          </div>

          {/* Notification privacy */}
          <div className="flex items-center justify-between">
            <div className="pr-3">
              <h3 className="text-sm font-medium">{t('settings.notifyContent')}</h3>
              <p className="text-[11px] text-text-secondary mt-0.5">{t('settings.notifyContentHint')}</p>
            </div>
            <button
              aria-label={t('settings.notifyContent')}
              className={`w-11 h-6 rounded-full transition-colors relative shrink-0 ${notifyContent ? 'bg-primary' : 'bg-border'}`}
              onClick={toggleNotifyContent}
            >
              <span
                className={`absolute top-0.5 w-5 h-5 rounded-full bg-white shadow transition-all ${
                  notifyContent ? 'left-[22px]' : 'left-0.5'
                }`}
              />
            </button>
          </div>

          {/* Developer mode: hover telemetry entry points on chat messages */}
          <div className="flex items-center justify-between">
            <div className="pr-3">
              <h3 className="text-sm font-medium">{t('settings.devMode')}</h3>
              <p className="text-[11px] text-text-secondary mt-0.5">{t('settings.devModeHint')}</p>
            </div>
            <button
              aria-label={t('settings.devMode')}
              className={`w-11 h-6 rounded-full transition-colors relative shrink-0 ${devMode ? 'bg-primary' : 'bg-border'}`}
              onClick={onToggleDevMode}
            >
              <span
                className={`absolute top-0.5 w-5 h-5 rounded-full bg-white shadow transition-all ${
                  devMode ? 'left-[22px]' : 'left-0.5'
                }`}
              />
            </button>
          </div>

          {/* Notifications test, local auto-backup, update check */}
          <div className="rounded-xl border p-3.5 space-y-3">
            <div className="flex items-center justify-between gap-3">
              <div className="min-w-0">
                <h3 className="text-sm font-medium">{t('settings.testNotify')}</h3>
                <p className="text-[11px] text-text-secondary mt-0.5">{t('settings.testNotifyHint')}</p>
              </div>
              <button className="btn-secondary text-xs shrink-0" onClick={testNotification}>
                {t('settings.testNotifyBtn')}
              </button>
            </div>
            <div className="flex items-center justify-between gap-3 border-t pt-3">
              <div className="min-w-0">
                <h3 className="text-sm font-medium">{t('settings.autoBackup')}</h3>
                <p className="text-[11px] text-text-secondary mt-0.5">{t('settings.autoBackupHint')}</p>
              </div>
              <button
                aria-label={t('settings.autoBackup')}
                className={`w-11 h-6 rounded-full transition-colors relative shrink-0 ${autoBackup ? 'bg-primary' : 'bg-border'}`}
                onClick={toggleAutoBackup}
              >
                <span
                  className={`absolute top-0.5 w-5 h-5 rounded-full bg-white shadow transition-all ${
                    autoBackup ? 'left-[22px]' : 'left-0.5'
                  }`}
                />
              </button>
            </div>
            {autoBackup && (
              <button className="btn-secondary text-xs" onClick={backupNow}>
                {t('settings.backupNow')}
              </button>
            )}
            <div className="flex items-center justify-between gap-3 border-t pt-3">
              <div className="min-w-0">
                <h3 className="text-sm font-medium">{t('settings.updateTitle')}</h3>
                <p className="text-[11px] text-text-secondary mt-0.5">
                  {updateMsg || t('settings.updateHint', { version })}
                </p>
              </div>
              <button className="btn-secondary text-xs shrink-0" onClick={checkForUpdate} disabled={updateBusy}>
                {updateBusy ? '…' : t('settings.checkUpdate')}
              </button>
            </div>
          </div>

          {/* Avatar */}
          <div>
            <h3 className="text-sm font-medium mb-2">{t('settings.avatar')}</h3>
            <div className="grid grid-cols-2 gap-1.5 mb-3">
              <button
                className={`btn-secondary text-sm ${tab === 'pixel' ? '!bg-primary/10 !border-primary' : ''}`}
                onClick={() => setTab('pixel')}
              >
                🎨 {t('setup.pixelDraw')}
              </button>
              <button
                className={`btn-secondary text-sm ${tab === 'upload' ? '!bg-primary/10 !border-primary' : ''}`}
                onClick={() => setTab('upload')}
              >
                🖼 {t('setup.avatarUpload')}
              </button>
            </div>
            {tab === 'pixel' ? (
              <div className="flex flex-col items-center gap-3">
                <PixelArtEditor value={pixel} onChange={setPixel} />
                <button
                  className="btn-primary text-sm w-full"
                  onClick={() => saveAvatar('pixel', pixel)}
                >
                  {t('common.save')}
                </button>
              </div>
            ) : (
              <button className="btn-secondary text-sm w-full" onClick={uploadImage}>
                {t('files.selectFile')}
              </button>
            )}
          </div>

          {/* Data backup */}
          <div>
            <h3 className="text-sm font-medium mb-2">{t('backup.title')}</h3>
            <div className="flex gap-1.5">
              <input
                type="password"
                className="input-field text-xs flex-1"
                placeholder={t('backup.exportPasswordPlaceholder')}
                value={backupPw}
                onChange={(e) => setBackupPw(e.target.value)}
                onKeyDown={(e) => e.key === 'Enter' && exportBackup()}
              />
              <button
                className="btn-primary text-xs shrink-0"
                onClick={exportBackup}
                disabled={backupBusy || !backupPw}
              >
                {backupBusy ? t('common.loading') : t('backup.exportButton')}
              </button>
            </div>
            <p className="text-[11px] text-text-secondary mt-1">{t('backup.exportHint')}</p>
            {/* Card 1: environment packages ride inside the container, so one
                file still carries everything; off by default because it
                exports settings the user may not mean to hand over. */}
            <label className="flex items-start gap-2 mt-2 cursor-pointer select-none">
              <input
                type="checkbox"
                className="mt-0.5"
                checked={backupIncludeEnv}
                onChange={(e) => setBackupIncludeEnv(e.target.checked)}
              />
              <span className="text-[11px] text-text-secondary">
                <span className="text-text-primary">{t('backup.includeEnv')}</span>
                <br />
                {t('backup.includeEnvHint')}
              </span>
            </label>
            {/* Card 7 honesty: ext_kv is not part of .ccconfig, so say it
                here instead of letting a restore silently drop it. */}
            <p className="text-[11px] text-amber-600 dark:text-amber-400 mt-1.5">
              {t('backup.extDataNote')}
            </p>
          </div>

          {/* v2 extensions (card 2): list + per-permission switches */}
          <ExtensionsSection />

          {/* 卡 G：包贡献到设置页的区块。宿主给外壳，包只给内容；门关了
              这里就是空的，而不是一个写着"不可用"的空盒子。 */}
          {sections.map((s) => (
            <div key={`${s.ext.id}:${s.view.id}`}>
              <div className="flex items-baseline justify-between gap-2 mb-1">
                <h3 className="text-sm font-medium">{s.title}</h3>
                <span className="text-[10px] text-text-secondary">{s.ext.name}</span>
              </div>
              <div className="rounded-xl overflow-hidden border border-black/5 dark:border-white/10 h-72">
                <ExtensionFrame
                  extensionId={s.ext.id}
                  viewId={s.view.id}
                  src={s.view.url}
                  title={s.view.title}
                  fill
                  rooms={s.ext.realtime}
                  services={s.ext.services}
                  host={{ closeToTray: reside }}
                />
              </div>
            </div>
          ))}

          {/* Config portability (B1): .ccconfig environment packages */}
          <ConfigPortability />

          {/* Privacy mode + private relay */}
          <div
            className={`rounded-xl border p-3.5 transition-colors ${
              privacyMode ? 'border-primary/40 bg-primary/5' : ''
            }`}
          >
            <div className="flex items-start justify-between gap-3">
              <div className="min-w-0">
                <h3 className="text-sm font-medium flex items-center gap-1.5">
                  <span aria-hidden>🛡️</span>
                  {t('settings.privacyMode')}
                </h3>
                <p className="text-[11px] text-text-secondary mt-0.5">
                  {t('settings.privacyModeHint')}
                </p>
              </div>
              <button
                className={`w-11 h-6 mt-0.5 rounded-full transition-colors relative shrink-0 ${
                  privacyMode ? 'bg-primary' : 'bg-border'
                }`}
                role="switch"
                aria-checked={privacyMode}
                onClick={togglePrivacyMode}
              >
                <span
                  className={`absolute top-0.5 w-5 h-5 rounded-full bg-white shadow transition-all ${
                    privacyMode ? 'left-[22px]' : 'left-0.5'
                  }`}
                />
              </button>
            </div>

            {privacyMode && (
              <div className="mt-2.5 space-y-2">
                <p className="text-[11px] font-medium text-amber-600 dark:text-amber-400">
                  {relay.trim()
                    ? t('settings.privacyRelayHint')
                    : t('settings.privacyP2PHint')}
                </p>
                <p className="text-[11px] text-amber-600/90 dark:text-amber-400/90 bg-amber-500/10 border border-amber-500/25 rounded-lg px-2.5 py-2">
                  ⚠️ {t('settings.privacyRestartWarning')}
                </p>
              </div>
            )}

            <div className="mt-3">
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
            </div>
          </div>

          {/* About (P1): live version, Gitee repository link, MIT license */}
          <div className="border-t pt-4">
            <h3 className="text-sm font-medium mb-2 text-center">{t('settings.about')}</h3>
            <div className="flex items-center justify-center gap-2 text-xs text-text-secondary">
              <span className="font-medium">💬 {t('app.name')}</span>
              <span className="rounded-full bg-surface-alt px-2 py-0.5 font-mono">v{version}</span>
            </div>
            <p className="mt-1 text-center text-[11px] text-text-secondary">{t('app.tagline')}</p>
            <div className="mt-2.5 flex justify-center">
              <button
                className="btn-secondary text-xs"
                onClick={() => {
                  openUrl(REPO_URL).catch((e) => showToast(String(e), 'err'));
                }}
              >
                🔗 {t('settings.aboutRepo')}
              </button>
            </div>
            <p className="mt-2 text-center text-[11px] text-text-secondary">
              {t('settings.aboutLicense')}
            </p>
          </div>
        </div>
      </div>
    </div>
  );
}
