// Global application state (Zustand)
//
// Drives the stage machine (compliance -> setup -> login -> main) and holds
// all live data synced with the Rust backend via events.

import { create } from 'zustand';
import { getCurrentWindow, UserAttentionType } from '@tauri-apps/api/window';
import i18n from '../i18n';
import { windowHidden, notify } from '../lib/notify';
import { rawError } from '../lib/errorDetail';
import {
  api,
  EVENTS,
  listenEvent,
  type AccountSwitchPhase,
  type AssistantTask,
  type DiscoveredPeer,
  type FileProgress,
  type FileStatusInfo,
  type FriendRow,
  type GroupRow,
  type MessageRow,
  type ProfileInfo,
  type SafetyCodeInfo,
  type TransferInfo,
  type UpdateInfo,
} from '../lib/api';

export type Stage = 'loading' | 'error' | 'compliance' | 'setup' | 'login' | 'main';

/** Real network state pushed by the Rust endpoint watcher (P2-2):
 *  online = home relay connected (relay disabled = direct/LAN only, still
 *  usable); connecting = hole punching / relay discovery in progress;
 *  offline = relay unreachable or no relay assigned. */
export type NetStatus = 'connecting' | 'online' | 'offline';

export type ThemeColor = 'blue' | 'purple' | 'green' | 'gray';

const THEME_COLORS: ThemeColor[] = ['blue', 'purple', 'green', 'gray'];

/** A theme pack worn from an extension (card 16). Colours only: the package
 *  may change the hue, never the material — blur, translucency and shadow
 *  belong to the host, which is what keeps text readable. A pack may also
 *  carry a host-derived surface palette (surface/ink pair) and one closed
 *  backdrop token the host paints (`stars` / `meteor`). */
export interface ThemePack {
  /** Extension id that ships it (the pack disappears with the package). */
  id: string;
  /** Preset slug inside the package (`default`, or `custom` when the
   *  package's studio pushed colours live through the bridge). */
  packId: string;
  name: string;
  /** Already in the stylesheet's triplet form: "47 109 246". */
  primaryRgb: string;
  accentRgb: string;
  /** Host-derived neutral palette; absent on a plain two-colour pack. */
  surfaceRgb?: string;
  surfaceAltRgb?: string;
  inkRgb?: string;
  textSecondaryRgb?: string;
  borderRgb?: string;
  /** True when `surfaceRgb` is a dark canvas (the host flips `dark`). */
  dark?: boolean;
  /** Closed vocabulary the host paints behind the chat: `stars` | `meteor`. */
  backdrop?: string;
}

const THEME_PACK_KEY = 'cchat-theme-pack';

function isTriplet(v: unknown): v is string {
  return (
    typeof v === 'string' &&
    v.split(' ').length === 3 &&
    v.split(' ').every((p) => /^\d{1,3}$/.test(p))
  );
}

function storedThemePack(): ThemePack | null {
  try {
    const raw = localStorage.getItem(THEME_PACK_KEY);
    if (!raw) return null;
    const v = JSON.parse(raw) as Partial<ThemePack>;
    // Garbage in storage must not paint the app black: every field has to be
    // there and shaped like what the host writes.
    if (
      typeof v.id !== 'string' ||
      typeof v.name !== 'string' ||
      !isTriplet(v.primaryRgb) ||
      !isTriplet(v.accentRgb)
    ) {
      return null;
    }
    const optionalTriplets = [
      v.surfaceRgb,
      v.surfaceAltRgb,
      v.inkRgb,
      v.textSecondaryRgb,
      v.borderRgb,
    ];
    if (optionalTriplets.some((t) => t !== undefined && !isTriplet(t))) return null;
    const hasSurface = typeof v.surfaceRgb === 'string';
    if (hasSurface && !(typeof v.surfaceAltRgb === 'string' && typeof v.inkRgb === 'string' && typeof v.textSecondaryRgb === 'string' && typeof v.borderRgb === 'string')) {
      return null;
    }
    if (v.backdrop !== undefined && !['stars', 'meteor'].includes(String(v.backdrop))) {
      return null;
    }
    return {
      ...(v as ThemePack),
      packId: typeof v.packId === 'string' ? v.packId : 'default',
    };
  } catch {
    return null;
  }
}

/** History page size for the initial load and every upward page. */
const HISTORY_PAGE_SIZE = 100;

function storedPref<T extends string>(key: string, allowed: T[], fallback: T): T {
  const v = localStorage.getItem(key);
  return allowed.includes(v as T) ? (v as T) : fallback;
}

export interface ActiveChat {
  id: string; // peer id (direct) or group topic (group)
  type: 'direct' | 'group';
  name: string;
  groupId?: number;
}

/** A message whose send FAILED outright — the backend refused it (peer is
 *  no longer a friend, group disbanded, …), so it never entered the delivery
 *  pipeline and exists ONLY in this UI-local list. This is distinct from the
 *  offline queue: messages to an unreachable peer are stored with is_sent=0
 *  and auto-redelivered; a failed send has no DB row. Clicking the red ❗
 *  on the bubble retries it as a fresh send. */
export interface FailedSend {
  /** Unique per-app-run negative id (DB row ids are positive). */
  localId: number;
  chatId: string;
  content: string;
  mentions?: string[];
  /** Raw technical reason the send was refused (shown under the retry hint). */
  error?: string;
  /** RFC3339 send-attempt time — orders the row inside the timeline. */
  timestamp: string;
}

interface Toast {
  text: string;
  kind: 'ok' | 'err';
  /** Raw, untranslated technical message shown beneath a humanized error. */
  detail?: string;
}

interface AppStore {
  stage: Stage;
  profile: ProfileInfo | null;
  language: string;
  darkMode: boolean;
  themeColor: ThemeColor;
  /** Theme pack currently worn (card 16). Wins over `themeColor` while set. */
  themePack: ThemePack | null;

  friends: FriendRow[];
  discovered: DiscoveredPeer[];
  groups: GroupRow[];
  /** Assistant scheduled tasks (卡 B). Refreshed on login and after any action. */
  assistantTasks: AssistantTask[];
  activeChat: ActiveChat | null;
  /** chat id -> messages in ascending order */
  messages: Record<string, MessageRow[]>;
  unread: Record<string, number>;
  /** Real network status from the backend watcher (P2-2). */
  netStatus: NetStatus;
  /** chat id -> sends the backend refused outright (UI-local red-❗ rows;
   *  they have no DB counterpart and vanish on logout / account switch). */
  failedSends: Record<string, FailedSend[]>;
  /** Upward history pagination: per-chat "fetch in progress" flag. */
  historyLoading: Record<string, boolean>;
  /** Upward history pagination: per-chat "no older pages left" flag. */
  historyExhausted: Record<string, boolean>;
  /** Rows fetched from the DB per chat (the pagination offset). Live
   *  arrivals don't advance it — the fetch window overlaps them and id
   *  dedupe drops the duplicates, so no gap can open. */
  historyFetched: Record<string, number>;
  transfers: Record<string, { info: TransferInfo; progress: number }>;
  /** group receipts: chat(topic) -> msg_id -> confirmed member count */
  receipts: Record<string, Record<string, number>>;
  safetyDialog: SafetyCodeInfo | null;
  settingsOpen: boolean;
  /** Which settings block to jump to when the modal opens (e.g. 'assistant'). */
  settingsSection: string | null;
  toast: Toast | null;
  /** Bumped whenever a group roster op is applied; drives live member refetch. */
  rosterTick: number;
  /** Whether notifications may include the sender name and message preview. */
  notifyContent: boolean;
  /** Muted group chats (chat ids): no desktop notification for plain
   *  messages — a mention of THIS account still forces one through. */
  mutedChats: string[];
  /** Pinned conversations (chat ids), pinned first in the lists. */
  pinnedChats: string[];
  /** Per-chat composer drafts (survive switching chats and restarts). */
  drafts: Record<string, string>;
  /** Divider anchor when opening a chat that had unread messages. */
  unreadDivider: { chatId: string; fromId: number } | null;
  /** Latest release info when the silent startup check finds a newer build. */
  updateInfo: UpdateInfo | null;
  /** Raw error from the last failed update check ('' when it succeeded). */
  updateError: string;
  /** Toggle a group chat's mute (persisted to localStorage). */
  toggleMuteChat: (chatId: string) => void;
  /** Pin/unpin a conversation (pinned rows sort to the top). */
  togglePinChat: (chatId: string) => void;
  /** Save/clear a chat's draft (persisted per account). */
  setDraft: (chatId: string, text: string) => void;
  /** Silent startup update check (also callable from Settings). */
  checkUpdate: () => Promise<UpdateInfo | null>;
  /** Developer mode: per-account, per-machine debugging stance. Read from the
   *  backend (the active profile's settings table), never from localStorage
   *  and never part of an export package. Reveals the telemetry panel entry
   *  points and lets the backend lift `ask` on doors in DEV_EDITABLE. */
  devMode: boolean;
  /** True while an account switch is in progress (global mask). */
  switching: boolean;
  /** Pending global-search jump: scroll this chat to the message row and
   *  flash it (cleared by the ChatWindow once the row has been shown). */
  jumpTarget: { chatId: string; messageId: number } | null;
  init: () => Promise<void>;
  setStage: (stage: Stage) => void;
  setProfile: (profile: ProfileInfo) => void;
  setLanguage: (lang: string) => void;
  toggleDarkMode: () => void;
  setThemeColor: (color: ThemeColor) => void;
  /** Wear an extension's theme pack. Colours only — never its material. */
  setThemePack: (pack: ThemePack) => void;
  clearThemePack: () => void;
  toggleNotifyContent: () => void;
  /** Turn developer mode on or off for this account on this machine (backend
   *  switch). Resolves after the backend confirms the stored value. */
  toggleDevMode: (on?: boolean) => Promise<void>;
  /** Read the active account's developer-mode switch from the backend. */
  loadDevMode: () => Promise<void>;
  setSettingsOpen: (open: boolean) => void;
  /** Open the settings modal, optionally landing on a specific block
   *  ('assistant' scrolls to and focuses the AI assistant model config). */
  openSettings: (section?: string) => void;
  /** Open a chat and land on a specific message row (global search hit).
   *  Loads history pages upward until the row is present; the ChatWindow
   *  performs the actual scroll + flash once the element exists. */
  jumpToMessage: (chat: ActiveChat, messageId: number) => Promise<void>;
  /** Drop a pending search jump (row never found / user navigated away). */
  clearJumpTarget: () => void;
  showToast: (text: string, kind?: 'ok' | 'err', ttl?: number, detail?: string) => void;
  dismissToast: () => void;

  refreshFriends: () => Promise<void>;
  refreshDiscovered: () => Promise<void>;
  refreshGroups: () => Promise<void>;
  refreshAssistantTasks: () => Promise<void>;
  /** Act on one pending task, then re-read the list. `run` posts a message. */
  assistantTaskAction: (taskId: string, action: 'run' | 'skip' | 'pause' | 'resume' | 'delete') => Promise<void>;
  /** 「全部跳过」——清零所有待处理任务。 */
  assistantSkipAllTasks: () => Promise<void>;
  openChat: (chat: ActiveChat) => Promise<void>;
  loadMessages: (chatId: string) => Promise<void>;
  /** Prepend one older history page to a chat (infinite scroll upward). */
  loadOlder: (chatId: string) => Promise<void>;
  loadReceipts: (chatId: string) => Promise<void>;
  /** Park a send the backend refused outright; renders as a red-❗ row. */
  addFailedSend: (chatId: string, content: string, mentions?: string[], error?: string) => void;
  removeFailedSend: (chatId: string, localId: number) => void;
  closeSafetyDialog: () => void;
  clearUnread: (chatId: string) => void;
  /** Zero every chat's unread at once (the sidebar "mark all read" button). */
  markAllRead: () => void;
  /** Pull the backend's current network status (catch-up for events that
   *  fired before the listeners were registered). */
  refreshNetStatus: () => void;
  /** Clear all account-scoped state (for logging out / switching accounts).
   *  Device-level state (stage, language, dark mode, UI prefs) is kept. */
  reset: () => void;
}

let toastTimer: ReturnType<typeof setTimeout> | undefined;

/** Local ids for failed sends (DB row ids are positive, so negative ids can
 *  never collide if the row is ever merged into a message list). */
let failedSeq = -1;

/** Generation counter for search jumps (see jumpToMessage). */
let jumpSeq = 0;

/** How many history pages a search jump may walk (100 rows each — enough
 *  for 4000 messages of backlog; beyond that the walk gives up gracefully). */
const JUMP_MAX_PAGES = 40;

/** Load the muted-chats list from localStorage (invalid → empty). */
function loadMutedChats(): string[] {
  try {
    const raw = JSON.parse(localStorage.getItem('cchat-muted-chats') ?? '[]');
    return Array.isArray(raw) ? raw.filter((v): v is string => typeof v === 'string') : [];
  } catch {
    return [];
  }
}

function loadPinnedChats(): string[] {
  try {
    const raw = JSON.parse(localStorage.getItem('cchat-pinned-chats') ?? '[]');
    return Array.isArray(raw) ? raw.filter((v): v is string => typeof v === 'string') : [];
  } catch {
    return [];
  }
}

function draftsKey(peerId: string) {
  return `cchat-drafts-${peerId}`;
}
function loadDrafts(peerId: string): Record<string, string> {
  try {
    const raw = JSON.parse(localStorage.getItem(draftsKey(peerId)) ?? '{}');
    if (!raw || typeof raw !== 'object') return {};
    const out: Record<string, string> = {};
    for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
      if (typeof v === 'string' && v) out[k] = v;
    }
    return out;
  } catch {
    return {};
  }
}

// --- Unread persistence (P2-1) --------------------------------------------
//
// The unread map survives restarts: it lives in localStorage, keyed by the
// account's peer id so multi-account installs never see each other's
// badges. Restored on login / account switch (see setProfile); written on
// every change via the store subscription below. localStorage inside the
// Tauri webview is stored under the app data dir, so it persists exactly as
// long as the account database does.
function unreadStorageKey(peerId: string): string {
  return `cchat-unread-${peerId}`;
}

/** Parse a persisted unread map; invalid or non-positive entries drop out. */
function loadPersistedUnread(peerId: string): Record<string, number> {
  try {
    const raw = JSON.parse(localStorage.getItem(unreadStorageKey(peerId)) ?? '{}');
    if (!raw || typeof raw !== 'object') return {};
    const out: Record<string, number> = {};
    for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
      if (typeof v === 'number' && Number.isFinite(v) && v > 0) out[k] = Math.floor(v);
    }
    return out;
  } catch {
    return {};
  }
}

function persistUnread(peerId: string, unread: Record<string, number>): void {
  try {
    localStorage.setItem(unreadStorageKey(peerId), JSON.stringify(unread));
  } catch {
    /* storage full/unavailable — badges just won't survive the restart */
  }
}

export const useAppStore = create<AppStore>((set, get) => ({
  stage: 'loading',
  profile: null,
  language: localStorage.getItem('cchat-lang') ?? 'system',
  darkMode: localStorage.getItem('cchat-dark') === '1',
  themeColor: storedPref('cchat-theme-color', THEME_COLORS, 'blue'),
  themePack: storedThemePack(),

  friends: [],
  discovered: [],
  groups: [],
  assistantTasks: [],
  activeChat: null,
  messages: {},
  unread: {},
  netStatus: 'connecting',
  failedSends: {},
  historyLoading: {},
  historyExhausted: {},
  historyFetched: {},
  transfers: {},
  receipts: {},
  safetyDialog: null,
  settingsOpen: false,
  settingsSection: null,
  toast: null,
  rosterTick: 0,
  notifyContent: localStorage.getItem('cchat-notify-content') !== '0',
  mutedChats: loadMutedChats(),
  pinnedChats: loadPinnedChats(),
  drafts: {},
  unreadDivider: null,
  updateInfo: null,
  updateError: '',
  togglePinChat: (chatId) => {
    const next = get().pinnedChats.includes(chatId)
      ? get().pinnedChats.filter((c) => c !== chatId)
      : [...get().pinnedChats, chatId];
    localStorage.setItem('cchat-pinned-chats', JSON.stringify(next));
    set({ pinnedChats: next });
  },
  setDraft: (chatId, text) => {
    const drafts = { ...get().drafts, [chatId]: text };
    if (!text) delete drafts[chatId];
    set({ drafts });
    const peer = get().profile?.peer_id;
    if (peer) {
      try {
        localStorage.setItem(draftsKey(peer), JSON.stringify(drafts));
      } catch {
        /* storage full — draft stays in memory */
      }
    }
  },
  checkUpdate: async () => {
    try {
      const info = await api.checkUpdate();
      set({ updateInfo: info, updateError: '' });
      return info;
    } catch (e) {
      set({ updateError: rawError(e) });
      return null;
    }
  },
  toggleMuteChat: (chatId) => {
    const next = get().mutedChats.includes(chatId)
      ? get().mutedChats.filter((c) => c !== chatId)
      : [...get().mutedChats, chatId];
    localStorage.setItem('cchat-muted-chats', JSON.stringify(next));
    set({ mutedChats: next });
  },
  devMode: false,
  switching: false,
  jumpTarget: null,

  init: async () => {
    try {
      const boot = await api.getBootstrap();
      registerEventHandlers(set, get);
      registerNotificationFocus(get);
      if (boot.data_restored) {
        get().showToast(i18n.t('backup.restoreSuccess'), 'ok');
      }
      if (!boot.compliance_accepted) {
        set({ stage: 'compliance' });
      } else if (!boot.user_exists) {
        set({ stage: 'setup' });
      } else {
        set({ stage: 'login' });
      }
    } catch (e) {
      console.error('bootstrap failed', e);
      set({ stage: 'error' });
    }
  },

  setStage: (stage) => set({ stage }),
  setProfile: (profile) => {
    set({ profile, unread: loadPersistedUnread(profile.peer_id), drafts: loadDrafts(profile.peer_id), unreadDivider: null });
    // Silent local snapshot (only if enabled in Settings) + release check.
    api.autoBackupIfDue().catch(() => {});
    void get().checkUpdate().then((info) => {
      if (info?.has_update) {
        get().showToast(i18n.t('settings.updateAvailableToast', { version: info.latest }), 'ok', 6000);
      }
    });
  },
  setLanguage: (lang) => {
    localStorage.setItem('cchat-lang', lang);
    // Persist for the backend too (used to pick the preferred relay region)
    api.setSetting('language', lang).catch(() => {});
    set({ language: lang });
  },
  toggleDarkMode: () => {
    const next = !get().darkMode;
    localStorage.setItem('cchat-dark', next ? '1' : '0');
    set({ darkMode: next });
  },
  setThemeColor: (color) => {
    localStorage.setItem('cchat-theme-color', color);
    // A preset and a pack are two answers to the same question. Picking a
    // preset is the user taking the pen back, so the pack comes off.
    localStorage.removeItem(THEME_PACK_KEY);
    set({ themeColor: color, themePack: null });
  },
  setThemePack: (pack) => {
    localStorage.setItem(THEME_PACK_KEY, JSON.stringify(pack));
    set({ themePack: pack });
  },
  clearThemePack: () => {
    localStorage.removeItem(THEME_PACK_KEY);
    set({ themePack: null });
  },
  toggleNotifyContent: () => {
    const next = !get().notifyContent;
    localStorage.setItem('cchat-notify-content', next ? '1' : '0');
    set({ notifyContent: next });
  },
  toggleDevMode: async (on) => {
    const next = on ?? !get().devMode;
    try {
      const saved = await api.setDevMode(next);
      set({ devMode: saved });
    } catch (e) {
      get().showToast(String(e), 'err');
    }
  },
  loadDevMode: async () => {
    try {
      set({ devMode: await api.getDevMode() });
    } catch {
      set({ devMode: false });
    }
  },
  setSettingsOpen: (open) =>
    set((s) => ({ settingsOpen: open, settingsSection: open ? s.settingsSection : null })),
  openSettings: (section) => set({ settingsOpen: true, settingsSection: section ?? null }),
  clearJumpTarget: () => set({ jumpTarget: null }),
  jumpToMessage: async (chat, messageId) => {
    // Generation guard: a newer jump (or an account reset) invalidates any
    // loop still walking an older chat's history pages.
    const gen = ++jumpSeq;
    const stale = () => gen !== jumpSeq;
    set({ activeChat: chat, jumpTarget: { chatId: chat.id, messageId } });
    get().clearUnread(chat.id);
    await get().loadMessages(chat.id);
    if (stale()) return;
    if (chat.type === 'group') {
      get().loadReceipts(chat.id).catch(() => {});
    }
    // Walk upward through history pages until the row is loaded. The
    // ChatWindow's jump effect performs the scroll + flash the moment the
    // element exists — reaching it here ends the walk.
    for (let page = 0; page < JUMP_MAX_PAGES; page++) {
      const s = get();
      const list = s.messages[chat.id] ?? [];
      if (list.some((m) => m.id === messageId)) return;
      if (stale()) return;
      if (s.historyExhausted[chat.id]) {
        // Whole history loaded and the row still is not there (deleted DB?
        // foreign account?) — the chat still opened; just drop the jump.
        set({ jumpTarget: null });
        return;
      }
      if (s.historyLoading[chat.id]) {
        // Another loader (user scroll) owns the fetch right now — wait.
        await new Promise((r) => setTimeout(r, 120));
        page--;
        continue;
      }
      await get().loadOlder(chat.id);
    }
    if (!stale()) set({ jumpTarget: null });
  },

  showToast: (text, kind = 'ok', ttl = 3000, detail) => {
    if (toastTimer) clearTimeout(toastTimer);
    // An error carrying raw detail stays up long enough to read it.
    const ttlMs = detail ? Math.max(ttl, 6000) : ttl;
    set({ toast: { text, kind, detail: detail || undefined } });
    toastTimer = setTimeout(() => set({ toast: null }), ttlMs);
  },
  dismissToast: () => {
    if (toastTimer) clearTimeout(toastTimer);
    set({ toast: null });
  },

  refreshFriends: async () => {
    try {
      const friends = await api.getFriends();
      set({ friends });
    } catch (e) {
      console.error(e);
    }
  },

  refreshDiscovered: async () => {
    try {
      const discovered = await api.getDiscoveredPeers();
      set({ discovered });
    } catch (e) {
      console.error(e);
    }
  },

  refreshGroups: async () => {
    try {
      const groups = await api.getGroups();
      set({ groups });
    } catch (e) {
      console.error(e);
    }
  },

  refreshAssistantTasks: async () => {
    try {
      const assistantTasks = await api.getAssistantTasks();
      set({ assistantTasks });
    } catch (e) {
      console.error(e);
    }
  },

  assistantTaskAction: async (taskId, action) => {
    try {
      await api.assistantTaskAction(taskId, action);
      // The backend runs the action in the background; the message it may post
      // arrives through NEW_MESSAGE. Only the task list needs re-reading.
      await get().refreshAssistantTasks();
    } catch (e) {
      get().showToast(String(e), 'err');
    }
  },

  assistantSkipAllTasks: async () => {
    try {
      await api.assistantSkipAllTasks();
      await get().refreshAssistantTasks();
    } catch (e) {
      get().showToast(String(e), 'err');
    }
  },

  openChat: async (chat) => {
    const unreadCount = get().unread[chat.id] ?? 0;
    set({ activeChat: chat });
    get().clearUnread(chat.id);
    set({ unreadDivider: null });
    await get().loadMessages(chat.id);
    if (unreadCount > 0) {
      const list = get().messages[chat.id] ?? [];
      const own = get().profile?.peer_id;
      const incoming = list.filter((m) => m.sender_peer_id !== own);
      const anchor = incoming.length >= unreadCount ? incoming[incoming.length - unreadCount] : incoming[0];
      if (anchor) set({ unreadDivider: { chatId: chat.id, fromId: anchor.id } });
    }
    if (chat.type === 'group') {
      get().loadReceipts(chat.id).catch(() => {});
    }
  },

loadMessages: async (chatId) => {
    try {
      // Backend returns newest-first; reverse for chronological display
      const rows = await api.getMessages(chatId, HISTORY_PAGE_SIZE, 0);
      rows.reverse();
      set((s) => ({
        messages: { ...s.messages, [chatId]: rows },
        historyFetched: { ...s.historyFetched, [chatId]: rows.length },
        historyExhausted: { ...s.historyExhausted, [chatId]: rows.length < HISTORY_PAGE_SIZE },
      }));
    } catch (e) {
      console.error(e);
    }
  },

  // Fetch the next older page and prepend it. Id-dedupe absorbs the overlap
  // with rows that arrived live since the last fetch (their insertion shifts
  // the DESC window; the overlap keeps the timeline contiguous either way).
  loadOlder: async (chatId) => {
    const s = get();
    if (s.historyLoading[chatId] || s.historyExhausted[chatId]) return;
    const list = s.messages[chatId] ?? [];
    if (list.length === 0) return;
    set((st) => ({ historyLoading: { ...st.historyLoading, [chatId]: true } }));
    try {
      const offset = s.historyFetched[chatId] ?? list.length;
      const rows = await api.getMessages(chatId, HISTORY_PAGE_SIZE, offset);
      const known = new Set(list.map((m) => m.id));
      const fresh = rows.filter((m) => !known.has(m.id));
      if (fresh.length > 0) {
        // Backend returns newest-first; reverse to chronological, prepend.
        fresh.reverse();
        set((st) => ({
          messages: { ...st.messages, [chatId]: [...fresh, ...(st.messages[chatId] ?? [])] },
        }));
      }
      set((st) => ({
        historyFetched: {
          ...st.historyFetched,
          [chatId]: (st.historyFetched[chatId] ?? list.length) + rows.length,
        },
        historyExhausted: { ...st.historyExhausted, [chatId]: rows.length < HISTORY_PAGE_SIZE },
        historyLoading: { ...st.historyLoading, [chatId]: false },
      }));
    } catch (e) {
      console.error(e);
      set((st) => ({ historyLoading: { ...st.historyLoading, [chatId]: false } }));
    }
  },

  loadReceipts: async (chatId) => {
    const pairs = await api.getReceiptCounts(chatId);
    const map: Record<string, number> = {};
    for (const [msgId, count] of pairs) map[msgId] = count;
    set((s) => ({ receipts: { ...s.receipts, [chatId]: map } }));
  },

  closeSafetyDialog: () => set({ safetyDialog: null }),

  addFailedSend: (chatId, content, mentions, error) =>
    set((s) => ({
      failedSends: {
        ...s.failedSends,
        [chatId]: [
          ...(s.failedSends[chatId] ?? []),
          {
            localId: failedSeq--,
            chatId,
            content,
            mentions,
            error,
            timestamp: new Date().toISOString(),
          },
        ],
      },
    })),

  removeFailedSend: (chatId, localId) =>
    set((s) => ({
      failedSends: {
        ...s.failedSends,
        [chatId]: (s.failedSends[chatId] ?? []).filter((f) => f.localId !== localId),
      },
    })),

  clearUnread: (chatId) => set((s) => ({ unread: { ...s.unread, [chatId]: 0 } })),

  markAllRead: () =>
    set((s) => {
      const unread: Record<string, number> = {};
      for (const k of Object.keys(s.unread)) unread[k] = 0;
      return { unread };
    }),

  refreshNetStatus: () => {
    api
      .getNetStatus()
      .then((status) => {
        if (status === 'online' || status === 'offline' || status === 'connecting') {
          set({ netStatus: status });
        }
      })
      .catch(() => {});
  },

  reset: () =>
    set({
      profile: null,
      friends: [],
      discovered: [],
      groups: [],
      activeChat: null,
      messages: {},
      unread: {},
      netStatus: 'connecting',
      failedSends: {},
      historyLoading: {},
      historyExhausted: {},
      historyFetched: {},
      transfers: {},
      receipts: {},
      safetyDialog: null,
      jumpTarget: null,
      drafts: {},
      unreadDivider: null,
      // Developer mode belongs to the account on this machine; switching or
      // logging out drops it until the next account's own switch is read.
      devMode: false,
    }),
}));

// ---------------------------------------------------------------------------
// Title-bar unread badge (P1)
// ---------------------------------------------------------------------------
// Cross-platform tray/taskbar stand-in: while real tray icons are platform
// specific, the OS window title carries the total unread count everywhere —
// "C-Chat" becomes "C-Chat (N)". document.title covers a plain browser; the
// Tauri window API updates the desktop window title.
const BASE_TITLE = 'C-Chat';

function applyWindowTitle(unread: Record<string, number>) {
  const total = Object.values(unread).reduce((a, b) => a + b, 0);
  api.setTrayUnread(total).catch(() => {});
  const title = total > 0 ? `${BASE_TITLE} (${total})` : BASE_TITLE;
  document.title = title;
  try {
    getCurrentWindow().setTitle(title).catch(() => {});
  } catch {
    /* not running inside a Tauri window — document.title is enough */
  }
}

useAppStore.subscribe((s, prev) => {
  if (s.unread === prev.unread) return;
  applyWindowTitle(s.unread);
  // P2-1: mirror every unread change into localStorage so the red badges
  // survive a restart. Skipped while logged out (reset) — the stored map of
  // the account must be left untouched until the next login restores it.
  if (s.profile?.peer_id) persistUnread(s.profile.peer_id, s.unread);
});

// ---------------------------------------------------------------------------
// Backend event wiring
// ---------------------------------------------------------------------------

// `init()` runs again after an account switch; listeners must only ever be
// registered once or every event would fire twice.
let eventHandlersRegistered = false;

function appendMessage(set: (fn: (s: AppStore) => Partial<AppStore>) => void, get: () => AppStore, msg: MessageRow) {
  const state = get();
  const list = state.messages[msg.chat_id] ?? [];
  if (list.some((m) => m.id === msg.id)) return; // dedupe
  const next = [...list, msg].sort((a, b) => a.id - b.id);
  set((s) => ({ messages: { ...s.messages, [msg.chat_id]: next } }));
  const active = state.activeChat;
  // Unread counts only chats NOT currently open on screen (an open chat is
  // read in real time) and never our own outgoing echoes.
  if (msg.sender_peer_id === state.profile?.peer_id) return;
  if (active && active.id === msg.chat_id) return;
  set((s) => ({ unread: { ...s.unread, [msg.chat_id]: (s.unread[msg.chat_id] ?? 0) + 1 } }));
}

// --- Desktop notifications -------------------------------------------------
//
// The most recent chat that produced a notification while the window was
// hidden. When the window regains focus (what clicking a desktop notification
// does), that conversation is opened.
let pendingNotifyChat: ActiveChat | null = null;
let pendingNotifyAt = 0;
let focusListenerRegistered = false;

function notificationBody(msg: MessageRow, showContent: boolean): string {
  if (!showContent) return i18n.t('notification.newMessage');
  // A late-arriving original whose Recall was applied first: never leak the
  // (cleared) content — the notification reads as a recall notice.
  if (msg.is_recalled) return i18n.t('notification.recalled');
  if (msg.content_type === 'image') return i18n.t('notification.image');
  if (msg.content_type === 'file') {
    return `${i18n.t('notification.file')} ${msg.file_name ?? ''}`.trim();
  }
  if (msg.content_type.startsWith('plugin:')) return i18n.t('plugins.notificationText');
  if (msg.content_type === 'card') {
    // Cards are JSON. A notification must show the forwarded text, not a wall
    // of braces, so pull the first text row out and fall back to the card
    // title if the payload is not a card we understand.
    try {
      const card = (JSON.parse(msg.content) as { card?: { title?: string; rows?: { type?: string; text?: string }[] } }).card;
      const first = card?.rows?.find((r) => r.type === 'text' && typeof r.text === 'string');
      const raw = first?.text ?? card?.title ?? '';
      return raw.length > 50 ? `${raw.slice(0, 50)}…` : raw;
    } catch {
      return i18n.t('notification.newMessage');
    }
  }
  const text = msg.content ?? '';
  return text.length > 50 ? `${text.slice(0, 50)}…` : text;
}

/** True when this message mentions OUR account: an explicit peer-id match,
 *  the "all" sentinel (@所有人) in `metadata.mentions`, or the textual
 *  fallback (senders that predate the mentions metadata). */
function isMentionedMessage(msg: MessageRow, ownPeerId: string): boolean {
  const m = msg.mentions ?? [];
  if (m.includes(ownPeerId) || m.includes('all')) return true;
  if (msg.content_type === 'text') {
    return /@所有人\b|@all\b/i.test(msg.content ?? '');
  }
  return false;
}

async function maybeNotifyMessage(get: () => AppStore, msg: MessageRow) {
  const own = get().profile?.peer_id;
  if (own && msg.sender_peer_id === own) return; // never notify our own messages
  // A mention of this account is HIGH PRIORITY: it forces a desktop
  // notification even when the group chat is muted.
  const mentioned = !!own && isMentionedMessage(msg, own);
  if (msg.chat_type === 'group' && !mentioned) {
    if (get().mutedChats.includes(msg.chat_id)) return; // muted: stay silent
  }
  const hidden = await windowHidden();

  // P2-3: taskbar/dock attention request. On Windows the taskbar button
  // flashes until the window regains focus; on macOS the dock icon bounces.
  // Fires for exactly the messages that also produce a desktop notification
  // (unfocused/minimized window) — a focused window never begs for attention.
  if (hidden) {
    try {
      await getCurrentWindow().requestUserAttention(UserAttentionType.Critical);
    } catch {
      /* attention request unavailable — the notification still goes out */
    }
  }
  if (!hidden) return;

  const showContent = get().notifyContent;
  let chat: ActiveChat;
  let title: string;
  if (msg.chat_type === 'group') {
    const group = get().groups.find((g) => g.topic === msg.chat_id);
    const groupName = group?.name ?? '';
    title = groupName ? `${groupName} · ${msg.sender_username}` : msg.sender_username;
    chat = { id: msg.chat_id, type: 'group', name: groupName || msg.sender_username, groupId: group?.id };
  } else {
    title = msg.sender_username;
    chat = { id: msg.chat_id, type: 'direct', name: msg.sender_username };
  }
  if (mentioned) title = `${i18n.t('notification.mentionTag')} ${title}`;
  if (!showContent && !mentioned) title = i18n.t('notification.newMessage');

  await notify(title || i18n.t('notification.newMessage'), notificationBody(msg, showContent));
  pendingNotifyChat = chat;
  pendingNotifyAt = Date.now();
}

function registerNotificationFocus(get: () => AppStore) {
  if (focusListenerRegistered) return;
  focusListenerRegistered = true;
  getCurrentWindow()
    .onFocusChanged(({ payload: focused }) => {
      // Regaining focus stops any outstanding attention request (P2-3:
      // Windows taskbar flash / macOS dock bounce).
      if (focused) {
        try {
          getCurrentWindow().requestUserAttention(null).catch(() => {});
        } catch {
          /* not inside a Tauri window */
        }
      }
      if (!focused || !pendingNotifyChat) return;
      if (Date.now() - pendingNotifyAt > 30000) {
        pendingNotifyChat = null;
        return;
      }
      const chat = pendingNotifyChat;
      pendingNotifyChat = null;
      get().openChat(chat).catch(() => {});
    })
    .catch(() => {});
}

function registerEventHandlers(
  set: (fn: (s: AppStore) => Partial<AppStore>) => void,
  get: () => AppStore,
) {
  if (eventHandlersRegistered) return;
  eventHandlersRegistered = true;

  // --- Multi-account: hot switch lifecycle ---------------------------------
  // preparing/teardown: clear all account-scoped state and raise the mask.
  // done: land on main when the backend auto-logged-in (profile present),
  // otherwise re-run init() to route to compliance/setup/login.
  listenEvent<AccountSwitchPhase>(EVENTS.accountSwitched, (p) => {
    if (p.phase === 'preparing' || p.phase === 'teardown') {
      get().reset();
      set(() => ({ switching: true, settingsOpen: false }));
    } else if (p.phase === 'done') {
      const profile = p.profile ?? null;
      if (profile) {
        // Restore the new account's persisted unread badges along with the
        // profile (P2-1) — same as a fresh login through setProfile.
        set(() => ({
          profile,
          switching: false,
          unread: loadPersistedUnread(profile.peer_id),
        }));
        Promise.all([
          get().refreshFriends(),
          get().refreshGroups(),
          get().refreshAssistantTasks(),
          get().loadDevMode(),
        ])
          .then(() => {
            set(() => ({ stage: 'main' }));
            get().refreshDiscovered();
          })
          .catch(() => set(() => ({ stage: 'main' })));
      } else {
        set(() => ({ switching: false }));
        get().init();
      }
    } else if (p.phase === 'failed') {
      set(() => ({ switching: false }));
      get().showToast(i18n.t('accounts.switchFailed'), 'err', undefined, p.error ?? undefined);
    }
  });

  listenEvent<MessageRow>(EVENTS.newMessage, (msg) => {
    appendMessage(set, get, msg);
    // Group metadata (learned name, member count) changes with each
    // incoming group message — keep the sidebar list fresh.
    if (msg.chat_type === 'group') {
      get().refreshGroups().catch(() => {});
    }
    maybeNotifyMessage(get, msg).catch(() => {});
  });

  listenEvent<{ id: number; is_sent: boolean; delivery_state?: string | null }>(
    EVENTS.messageStatus,
    ({ id, is_sent, delivery_state }) => {
      set((s) => {
        const messages: Record<string, MessageRow[]> = {};
        for (const [chatId, list] of Object.entries(s.messages)) {
          messages[chatId] = list.map((m) =>
            m.id === id
              ? { ...m, is_sent, delivery_state: delivery_state ?? (is_sent ? 'sent' : 'pending') }
              : m,
          );
        }
        return { messages };
      });
    },
  );

  // A message was recalled (by us or by the peer): flip the row into the
  // compact "recalled" notice. The backend already cleared the content —
  // the store mirrors the flag so the bubble re-renders immediately.
  listenEvent<{ chat_id: string; message_id: number; msg_id?: string }>(
    EVENTS.messageRecalled,
    (p) => {
      set((s) => {
        const messages: Record<string, MessageRow[]> = {};
        for (const [chatId, list] of Object.entries(s.messages)) {
          messages[chatId] = list.map((m) =>
            m.id === p.message_id
              ? { ...m, is_recalled: true, content: '', thumbnail: undefined }
              : m,
          );
        }
        return { messages };
      });
    },
  );

  listenEvent<MessageRow>(EVENTS.messageUpdated, (row) => {
    set((s) => {
      const list = s.messages[row.chat_id];
      if (!list) return {};
      const has = list.some((m) => m.id === row.id);
      const next = has
        ? list.map((m) => (m.id === row.id ? row : m))
        : [...list, row].sort((a, b) => a.id - b.id);
      return { messages: { ...s.messages, [row.chat_id]: next } };
    });
  });

  listenEvent<FriendRow | null>(EVENTS.friendRequest, (req) => {
    get().refreshFriends();
    get().showToast('📩 ' + i18n.t('friends.newRequest'), 'ok');
    (async () => {
      if (!(await windowHidden())) return;
      const showContent = get().notifyContent;
      const title = showContent ? req?.username ?? '' : i18n.t('notification.newMessage');
      const body = showContent
        ? i18n.t('friends.requestBody')
        : i18n.t('notification.newMessage');
      await notify(title || i18n.t('notification.newMessage'), body);
    })().catch(() => {});
  });

  listenEvent<FriendRow | null>(EVENTS.friendAccepted, () => {
    get().refreshFriends();
  });

  listenEvent<string>(EVENTS.friendRejected, () => {
    get().refreshFriends();
  });

  listenEvent<string>(EVENTS.friendRemoved, () => {
    get().refreshFriends();
    get().showToast(i18n.t('friends.removedByPeer'), 'ok');
  });

  listenEvent<string>(EVENTS.peerOnline, (peerId) => {
    set((s) => ({
      friends: s.friends.map((f) => (f.peer_id === peerId ? { ...f, online: true } : f)),
    }));
    // The verdict (direct/relay) lands a moment later; read it once now and
    // again when `peer-link` says the path changed.
    void get().refreshFriends();
  });

  listenEvent<string>(EVENTS.peerOffline, (peerId) => {
    set((s) => ({
      friends: s.friends.map((f) =>
        f.peer_id === peerId ? { ...f, online: false, link: 'offline' as const } : f,
      ),
    }));
  });

  // Path verdicts are recomputed by the backend while a connection lives
  // (hole punching finishes after the handshake), so the dot follows the link
  // from amber to green without the user doing anything.
  listenEvent<string>(EVENTS.peerLink, () => {
    void get().refreshFriends();
  });

  listenEvent<DiscoveredPeer>(EVENTS.peerDiscovered, (peer) => {
    set((s) => {
      const rest = s.discovered.filter((p) => p.peer_id !== peer.peer_id);
      return { discovered: [...rest, peer] };
    });
  });

  // mDNS saw a new LAN node: show a placeholder immediately; the Hello
  // handshake that follows replaces it with the full profile above.
  listenEvent<{ peer_id: string }>(EVENTS.lanPeerFound, ({ peer_id }) => {
    set((s) => {
      if (s.discovered.some((p) => p.peer_id === peer_id)) return {};
      return {
        discovered: [
          ...s.discovered,
          { peer_id, username: '', avatar_type: '', avatar_data: '' },
        ],
      };
    });
  });

  listenEvent<{ peer_id: string }>(EVENTS.lanPeerLost, ({ peer_id }) => {
    set((s) => ({ discovered: s.discovered.filter((p) => p.peer_id !== peer_id) }));
  });

  listenEvent<string>(EVENTS.connectFailed, (raw) => {
    get().showToast(i18n.t('common.connectFailed'), 'err', undefined, rawError(raw));
  });

  listenEvent<string>(EVENTS.privacyRejected, (raw) => {
    get().showToast(i18n.t('common.peerPrivacyRejected'), 'err', 6000, rawError(raw));
  });

  // --- Real network status (P2-2) -------------------------------------------
  // The backend watcher pushes "connecting" / "online" / "offline" whenever
  // the iroh endpoint's reachability flips; refreshNetStatus() covers the
  // value that was current before this listener existed.
  listenEvent<string>(EVENTS.netStatus, (status) => {
    if (status === 'online' || status === 'offline' || status === 'connecting') {
      set(() => ({ netStatus: status }));
    }
  });

  listenEvent<FileProgress>(EVENTS.fileProgress, (p) => {
    set((s) => {
      const cur = s.transfers[p.transfer_id];
      const info = cur?.info ?? {
        id: p.transfer_id,
        peer_id: '',
        file_name: '',
        file_size: p.total,
        transferred: p.transferred,
        direction: p.direction,
        status: 'active',
      };
      return {
        transfers: {
          ...s.transfers,
          [p.transfer_id]: {
            info: { ...info, transferred: p.transferred, file_size: p.total },
            progress: p.total > 0 ? p.transferred / p.total : 0,
          },
        },
      };
    });
  });

  listenEvent<{ transfer_id: string; path: string; direction: string }>(
    EVENTS.transferComplete,
    (done) => {
      set((s) => {
        const cur = s.transfers[done.transfer_id];
        const transfers = cur
          ? {
              ...s.transfers,
              [done.transfer_id]: { info: { ...cur.info, status: 'completed' }, progress: 1 },
            }
          : s.transfers;
        const messages: Record<string, MessageRow[]> = {};
        for (const [chatId, list] of Object.entries(s.messages)) {
          messages[chatId] = list.map((m) =>
            m.transfer_id === done.transfer_id
              ? { ...m, file_status: 'completed', transfer_path: done.path }
              : m,
          );
        }
        return { transfers, messages };
      });
      get().refreshGroups().catch(() => {});
    },
  );

  listenEvent<string>(EVENTS.transferFailed, (id) => {
    set((s) => {
      const cur = s.transfers[id];
      if (!cur) return {};
      return {
        transfers: { ...s.transfers, [id]: { info: { ...cur.info, status: 'failed' }, progress: cur.progress } },
      };
    });
  });

  // Update the file-message badge live when a transfer is accepted/declined.
  listenEvent<FileStatusInfo>(EVENTS.fileStatus, (info) => {
    set((s) => {
      const messages: Record<string, MessageRow[]> = {};
      for (const [chatId, list] of Object.entries(s.messages)) {
        messages[chatId] = list.map((m) =>
          m.transfer_id === info.transfer_id
            ? { ...m, file_status: info.status, transfer_path: info.path ?? m.transfer_path }
            : m,
        );
      }
      const cur = s.transfers[info.transfer_id];
      const transfers = cur
        ? {
            ...s.transfers,
            [info.transfer_id]: { info: { ...cur.info, status: info.status }, progress: cur.progress },
          }
        : s.transfers;
      return { messages, transfers };
    });
  });

  listenEvent<SafetyCodeInfo>(EVENTS.safetyCode, (info) => {
    set(() => ({ safetyDialog: info }));
  });

  // --- Group v2 events -----------------------------------------------------
  const refreshGroupsQuiet = () => get().refreshGroups().catch(() => {});
  listenEvent<{ group_id: number }>(EVENTS.groupRosterUpdated, () => {
    refreshGroupsQuiet();
    set((s) => ({ rosterTick: s.rosterTick + 1 }));
  });
  listenEvent<{ group_id: number }>(EVENTS.groupMetaUpdated, refreshGroupsQuiet);
  listenEvent<{ group_id: number }>(EVENTS.groupCodesUpdated, refreshGroupsQuiet);
  listenEvent<{ group_id: number }>(EVENTS.groupDisbanded, () => {
    refreshGroupsQuiet();
    get().showToast(i18n.t('groups.groupDisbanded'), 'err');
  });
  listenEvent<{ group_id: number; topic: string }>(EVENTS.groupRemoved, (p) => {
    refreshGroupsQuiet();
    const active = get().activeChat;
    if (active && active.id === p.topic) {
      set(() => ({ activeChat: null }));
    }
  });
  listenEvent<{ chat_id: string; msg_id: string; peer_id: string }>(EVENTS.groupReceipt, (r) => {
    set((s) => {
      const chat = s.receipts[r.chat_id] ?? {};
      return {
        receipts: {
          ...s.receipts,
          [r.chat_id]: { ...chat, [r.msg_id]: (chat[r.msg_id] ?? 0) + 1 },
        },
      };
    });
  });
}
