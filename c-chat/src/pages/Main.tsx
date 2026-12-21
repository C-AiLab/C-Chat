// Main layout: global search strip (LM Studio style) on top, then the
// sidebar (profile + friends/groups tabs) and chat area row below it

import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useAppStore } from '../stores/appStore';
import { api } from '../lib/api';
import Avatar from '../components/Avatar';
import ChatWindow from '../components/ChatWindow';
import FriendPanel from '../components/FriendPanel';
import GroupPanel from '../components/GroupPanel';
import GlobalSearchBar from '../components/GlobalSearchBar';
import SettingsModal from '../components/SettingsModal';
import SafetyCodeDialog from '../components/SafetyCodeDialog';
import AssistantTasksDialog from '../components/AssistantTasksDialog';
import AccountSwitcher from '../components/AccountSwitcher';
import ExtensionSidebar, { type SidebarViewItem } from '../components/ExtensionSidebar';
import ExtensionFrame from '../components/ExtensionFrame';
import { useIsMobile } from '../lib/useIsMobile';

const FALLBACK_KEYS: Record<string, string> = {
  empty: 'settings.relayFallbackEmpty',
  invalid: 'settings.relayFallbackInvalid',
  unreachable: 'settings.relayFallbackUnreachable',
  'privacy-invalid': 'settings.relayFallbackPrivacyInvalid',
  'privacy-unreachable': 'settings.relayFallbackPrivacyUnreachable',
};

export default function Main() {
  const { t } = useTranslation();
  const profile = useAppStore((s) => s.profile);
  const openSettings = useAppStore((s) => s.openSettings);
  const toast = useAppStore((s) => s.toast);
  const showToast = useAppStore((s) => s.showToast);
  const dismissToast = useAppStore((s) => s.dismissToast);
  const netStatus = useAppStore((s) => s.netStatus);
  const unread = useAppStore((s) => s.unread);
  // Incoming friend requests are only visible inside the friends tab; a badge
  // on the tab itself is the only thing that tells someone to go look.
  const friendRequests = useAppStore((s) =>
    s.friends.reduce((n, f) => n + (!f.is_accepted && f.is_incoming ? 1 : 0), 0),
  );
  const markAllRead = useAppStore((s) => s.markAllRead);
  const refreshNetStatus = useAppStore((s) => s.refreshNetStatus);
  const activeChat = useAppStore((s) => s.activeChat);
  const isMobile = useIsMobile();
  const devMode = useAppStore((s) => s.devMode);
  const toggleDevMode = useAppStore((s) => s.toggleDevMode);
  const [tab, setTab] = useState<'friends' | 'groups' | 'ext'>('friends');

  // Keyboard shortcuts: Ctrl/Cmd+1..9 opens the Nth conversation (pinned
  // first, then friends, then groups); Alt+↑/↓ jumps between unread chats.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const st = useAppStore.getState();
      const target = e.target as HTMLElement | null;
      const typing =
        target &&
        (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable);
      if ((e.ctrlKey || e.metaKey) && !e.altKey && /^[1-9]$/.test(e.key)) {
        const friends = st.friends.filter((f) => f.is_accepted);
        const sortedFriends = [...friends].sort(
          (a, b) =>
            Number(st.pinnedChats.includes(b.peer_id)) - Number(st.pinnedChats.includes(a.peer_id)),
        );
        const sortedGroups = [...st.groups].sort(
          (a, b) =>
            Number(st.pinnedChats.includes(b.topic)) - Number(st.pinnedChats.includes(a.topic)),
        );
        const chats = [
          ...sortedFriends.map((f) => ({ id: f.peer_id, type: 'direct' as const, name: f.username })),
          ...sortedGroups
            .filter((g) => !g.disbanded)
            .map((g) => ({ id: g.topic, type: 'group' as const, name: g.name, groupId: g.id })),
        ];
        const pick = chats[Number(e.key) - 1];
        if (pick) {
          e.preventDefault();
          st.openChat(pick);
        }
        return;
      }
      if (e.altKey && (e.key === 'ArrowDown' || e.key === 'ArrowUp') && !typing) {
        const unreadIds = Object.entries(st.unread)
          .filter(([, n]) => n > 0)
          .map(([id]) => id);
        if (!unreadIds.length) return;
        e.preventDefault();
        const idx = st.activeChat ? unreadIds.indexOf(st.activeChat.id) : -1;
        const next =
          e.key === 'ArrowDown'
            ? unreadIds[(idx + 1 + unreadIds.length) % unreadIds.length]
            : unreadIds[(idx - 1 + unreadIds.length) % unreadIds.length];
        const f = st.friends.find((x) => x.is_accepted && x.peer_id === next);
        if (f) {
          st.openChat({ id: f.peer_id, type: 'direct', name: f.username });
          return;
        }
        const g = st.groups.find((x) => x.topic === next);
        if (g) st.openChat({ id: g.topic, type: 'group', name: g.name, groupId: g.id });
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
  // The work area hosts "chat" plus any enabled `tab` view. `null` = chat.
  const [tabViews, setTabViews] = useState<SidebarViewItem[]>([]);
  const [activeTabView, setActiveTabView] = useState<string | null>(null);

  // Enabled extensions that declare a sidebar view. Loaded once per mount;
  // the tab itself does not exist when this list is empty, which is why an
  // app with no extensions looks exactly like it did before card 5.
  const [sidebarViews, setSidebarViews] = useState<SidebarViewItem[]>([]);
  useEffect(() => {
    // Phone lite mode: no extension registry, no plugin tabs.
    if (isMobile) {
      setSidebarViews([]);
      setTabViews([]);
      return;
    }
    let alive = true;
    api
      .listExtensions()
      .then((list) => {
        if (!alive) return;
        const items = list
          .filter((e) => e.state === 'enabled')
          // Card 33: filling the sidebar is its own door. A package whose
          // `ui:sidebar` was refused keeps its files, its grant rows and its
          // settings card — it simply has no panel here, which is what "no"
          // means for a container.
          .filter((e) => (e.services ?? []).includes('sidebar'))
          .flatMap((e) =>
            e.views
              .filter((v) => v.container === 'sidebar')
              .map((v) => ({ ext: e, view: v })),
          );
        setSidebarViews(items);
        setTabViews(
          list
            .filter((e) => e.state === 'enabled')
            .flatMap((e) =>
              e.views
                .filter((v) => v.container === 'tab')
                .map((v) => ({ ext: e, view: v })),
            ),
        );
      })
      .catch(() => {
        /* a broken package list must not break the main window */
      });
    return () => {
      alive = false;
    };
    // devMode can change which `services` a package is offered, so the list
    // is re-read when the switch flips.
  }, [devMode, isMobile]);

  const totalUnread = Object.values(unread).reduce((a, b) => a + b, 0);

  const fallbackChecked = useRef(false);
  useEffect(() => {
    if (fallbackChecked.current) return;
    fallbackChecked.current = true;
    api
      .getRelayFallbackNotice()
      .then((notice) => {
        if (!notice) return;
        showToast(t(FALLBACK_KEYS[notice.reason] ?? 'settings.relayFallbackInvalid'), 'err', 5000);
      })
      .catch(() => {});
  }, [t, showToast]);

  // Catch up with the network status the backend watcher may have decided
  // before this component mounted (later changes arrive via `net-status`).
  const netChecked = useRef(false);
  useEffect(() => {
    if (netChecked.current) return;
    netChecked.current = true;
    refreshNetStatus();
  }, [refreshNetStatus]);

  return (
    <div className="h-full flex flex-col">
      {/* Global search strip: spans the whole window, above the sidebar
          AND the chat area — results pop up as a centered card below it.
          (Formerly mounted through the window.titlebar.center slot;
          inlined back after the plugin-subsystem excision.) */}
      <GlobalSearchBar />

      {/* Developer mode is on for this account on this computer: say so on
          every screen until it is switched off again, with a one-click way
          back. */}
      {!isMobile && devMode && (
        <div className="flex items-center justify-between gap-3 px-3 py-1.5 text-xs bg-amber-500/15 border-b border-amber-500/40 text-amber-700 dark:text-amber-300 shrink-0">
          <span className="truncate">{t('settings.devModeBanner')}</span>
          <button
            className="btn-secondary !py-0.5 !px-2 text-[11px] shrink-0"
            onClick={() => toggleDevMode(false)}
          >
            {t('settings.devModeOff')}
          </button>
        </div>
      )}

      <div className="flex flex-1 min-h-0">
        {/* Sidebar. On phones the two columns become one pane at a time:
            the list fills the screen until a chat is opened, then the chat
            takes over (its header carries the back button). */}
        <aside
          className={`panel border-r flex flex-col shrink-0 ${
            isMobile ? (activeChat ? 'hidden' : 'flex-1 w-full !border-r-0') : 'w-72'
          }`}
        >
          {/* Profile header */}
          <div className="p-3 flex items-center gap-2.5 border-b">
            <Avatar
              type={profile?.avatar_type}
              data={profile?.avatar_data}
              name={profile?.username}
              size={40}
            />
            <div className="min-w-0 flex-1">
              <div className="font-semibold text-sm truncate">{profile?.username}</div>
              {/* Real network state (P2-2): green = home relay connected,
                  pulsing amber = connecting / hole punching, red = offline. */}
              <div className="flex items-center gap-1.5 text-[11px]">
                <span
                  className={
                    netStatus === 'online'
                      ? 'inline-block w-2 h-2 rounded-full bg-emerald-500'
                      : netStatus === 'connecting'
                        ? 'inline-block w-2 h-2 rounded-full bg-amber-400 animate-pulse'
                        : 'inline-block w-2 h-2 rounded-full bg-red-500'
                  }
                  aria-hidden
                />
                <span
                  className={
                    netStatus === 'online'
                      ? 'text-green-500'
                      : netStatus === 'connecting'
                        ? 'text-amber-500'
                        : 'text-red-500'
                  }
                >
                  {netStatus === 'online'
                    ? t('friends.online')
                    : netStatus === 'connecting'
                      ? t('common.connecting')
                      : t('friends.offline')}
                </span>
              </div>
            </div>
            <button
              className="icon-btn w-9 h-9 text-lg"
              onClick={() => openSettings()}
              title={t('settings.title')}
            >
              ⚙️
            </button>
          </div>

          {/* Tabs */}
          <div className="flex p-2 gap-1 items-center">
            <button
              className={`flex-1 py-1.5 rounded-lg text-sm font-medium transition-colors ${
                tab === 'friends' ? 'bg-primary/10 text-primary' : 'text-text-secondary hover:bg-surface-alt'
              }`}
              onClick={() => setTab('friends')}
            >
              <span className="relative inline-block">
                {t('friends.title')}
                {friendRequests > 0 && (
                  <span className="absolute -top-1.5 -right-3 min-w-[16px] h-4 px-1 rounded-full bg-red-500 text-white text-[10px] leading-4 text-center">
                    {friendRequests}
                  </span>
                )}
              </span>
            </button>
            <button
              className={`flex-1 py-1.5 rounded-lg text-sm font-medium transition-colors ${
                tab === 'groups' ? 'bg-primary/10 text-primary' : 'text-text-secondary hover:bg-surface-alt'
              }`}
              onClick={() => setTab('groups')}
            >
              {t('groups.title')}
            </button>
            {/* Extensions tab exists only on desktop, when something is actually there. */}
            {!isMobile && sidebarViews.length > 0 && (
              <button
                className={`flex-1 py-1.5 rounded-lg text-sm font-medium transition-colors ${
                  tab === 'ext' ? 'bg-primary/10 text-primary' : 'text-text-secondary hover:bg-surface-alt'
                }`}
                onClick={() => setTab('ext')}
                title={sidebarViews.map((i) => `${i.ext.name} · ${i.view.title}`).join('\n')}
              >
                {t('extensions.sidebarTab')}
              </button>
            )}
            {/* Mark every chat as read in one click (P2-1). Visible only while
                there is anything unread — the zero-badge state stays clean. */}
            {totalUnread > 0 && (
              <button
                className="shrink-0 px-1.5 py-1 rounded-lg text-xs text-text-secondary hover:bg-surface-alt transition-colors whitespace-nowrap"
                onClick={markAllRead}
                title={t('chat.markAllRead')}
              >
                {t('chat.markAllRead')}
              </button>
            )}
          </div>

          {tab === 'friends' && <FriendPanel />}
          {tab === 'groups' && <GroupPanel />}
          {tab === 'ext' && (isMobile ? <FriendPanel /> : <ExtensionSidebar items={sidebarViews} />)}

          {/* Account switcher pinned to the sidebar bottom (desktop only). */}
          {!isMobile && <AccountSwitcher />}
        </aside>

        {/* Work area: chat plus any `tab` views. With no tab views this is
            exactly the single-pane chat it has always been. */}
        <main
          className={`flex-1 flex min-w-0 flex-col min-h-0 ${
            isMobile && !activeChat ? 'hidden' : ''
          }`}
        >
          {!isMobile && tabViews.length > 0 && (
            <div className="flex items-center gap-1 px-3 py-1.5 border-b overflow-x-auto shrink-0">
              <button
                className={`text-xs px-2.5 py-1 rounded transition-colors whitespace-nowrap ${
                  activeTabView === null
                    ? 'bg-primary/10 text-primary'
                    : 'text-text-secondary hover:bg-surface-alt'
                }`}
                onClick={() => setActiveTabView(null)}
              >
                {t('chat.title')}
              </button>
              {tabViews.map((it) => {
                const key = `${it.ext.id}:${it.view.id}`;
                return (
                  <button
                    key={key}
                    className={`text-xs px-2.5 py-1 rounded transition-colors whitespace-nowrap ${
                      activeTabView === key
                        ? 'bg-primary/10 text-primary'
                        : 'text-text-secondary hover:bg-surface-alt'
                    }`}
                    onClick={() => setActiveTabView(key)}
                    title={it.view.description || it.view.entry}
                  >
                    {it.view.title}
                  </button>
                );
              })}
            </div>
          )}
          {/* Chat stays mounted while a tab view is shown: a look at a panel
              must not throw away a half-written draft. */}
          <div className={`flex-1 min-w-0 min-h-0 ${activeTabView === null || isMobile ? 'flex' : 'hidden'}`}>
            <ChatWindow />
          </div>
          {!isMobile && activeTabView !== null && (
            <div className="flex-1 min-w-0 min-h-0 flex">
              {(() => {
                const current =
                  tabViews.find((it) => `${it.ext.id}:${it.view.id}` === activeTabView) ?? tabViews[0];
                return (
                  <ExtensionFrame
                    extensionId={current.ext.id}
                    viewId={current.view.id}
                    src={current.view.url}
                    title={current.view.title}
                    fill
                    rooms={current.ext.realtime}
                    services={current.ext.services}
                  />
                );
              })()}
            </div>
          )}
        </main>
      </div>

      {/* Overlays */}
      <SettingsModal />
      <SafetyCodeDialog />
      {!isMobile && <AssistantTasksDialog />}
      {toast && (
        <div
          className={`fixed bottom-5 left-1/2 -translate-x-1/2 px-4 py-2.5 rounded-xl text-sm text-white shadow-lg z-50 cursor-pointer select-none ${
            toast.kind === 'ok' ? 'bg-slate-800' : 'bg-red-500'
          }`}
          onClick={dismissToast}
          title={t('common.close')}
        >
          {toast.text}
        </div>
      )}
    </div>
  );
}
