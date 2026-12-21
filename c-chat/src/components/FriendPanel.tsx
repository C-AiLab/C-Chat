// Friend panel: list with online status, pending requests, add friend

import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { confirm } from '@tauri-apps/plugin-dialog';
import { api } from '../lib/api';
import { useAppStore } from '../stores/appStore';
import Avatar from './Avatar';
import { useIsMobile } from '../lib/useIsMobile';

/**
 * One dot per friend, its colour is the transport's own verdict — the same
 * shape the extension permission rows use, for the same reason: the list is
 * read at a glance, not operated.
 *
 *   green  hole punch worked, traffic is peer to peer
 *   amber  punch failed, traffic goes through a relay
 *   red    they were reachable, the last dial failed
 *   grey   no connection right now
 */
const LINK_DOT: Record<string, string> = {
  direct: 'bg-emerald-500 shadow-[0_0_0_3px_rgba(16,185,129,0.16)]',
  relay: 'bg-amber-500 shadow-[0_0_0_3px_rgba(245,158,11,0.16)]',
  failed: 'bg-red-500 shadow-[0_0_0_3px_rgba(239,68,68,0.16)]',
  offline: 'bg-slate-400/80',
};

const LINK_KEY: Record<string, string> = {
  direct: 'friends.linkDirect',
  relay: 'friends.linkRelay',
  failed: 'friends.linkFailed',
  offline: 'friends.linkOffline',
};

export default function FriendPanel() {
  const { t } = useTranslation();
  const isMobile = useIsMobile();
  const friends = useAppStore((s) => s.friends);
  const discovered = useAppStore((s) => s.discovered);
  const profile = useAppStore((s) => s.profile);
  const unread = useAppStore((s) => s.unread);
  const openChat = useAppStore((s) => s.openChat);
  const refreshFriends = useAppStore((s) => s.refreshFriends);
  const refreshDiscovered = useAppStore((s) => s.refreshDiscovered);
  const showToast = useAppStore((s) => s.showToast);
  const pinnedChats = useAppStore((s) => s.pinnedChats);
  const togglePinChat = useAppStore((s) => s.togglePinChat);

  const [showAdd, setShowAdd] = useState(false);
  const [peerIdInput, setPeerIdInput] = useState('');
  const [busy, setBusy] = useState(false);
  const [addingPeer, setAddingPeer] = useState('');

  const accepted = useMemo(() => {
    // Phone lite mode: only real people, no built-in assistant.
    const list = friends.filter((f) => f.is_accepted && (!isMobile || f.kind !== 'assistant'));
    return [...list].sort(
      (a, b) =>
        Number(pinnedChats.includes(b.peer_id)) - Number(pinnedChats.includes(a.peer_id)),
    );
  }, [friends, pinnedChats, isMobile]);
  const incoming = friends.filter((f) => f.is_incoming && !f.is_accepted);
  // A pending non-incoming row IS an outgoing request, even after a Hello
  // filled in the peer's username — do not filter on `username === ''`, that
  // made pending rows silently vanish from the list (and, before the backend
  // upsert fix, hid incoming requests entirely).
  const outgoing = friends.filter((f) => !f.is_incoming && !f.is_accepted);

  // LAN-discovered devices: pushed live by the backend (mDNS + Hello
  // handshake). Already-friends and ourselves are filtered out.
  const lanDevices = discovered.filter(
    (p) =>
      p.peer_id !== profile?.peer_id &&
      !friends.some((f) => f.peer_id === p.peer_id),
  );

  const addByPeerId = async (peerId: string): Promise<boolean> => {
    try {
      await api.addFriend(peerId);
      showToast(t('friends.requestSent'), 'ok');
      refreshFriends();
      refreshDiscovered();
      return true;
    } catch (e) {
      showToast(String(e), 'err');
      return false;
    }
  };

  const addById = async () => {
    let id = peerIdInput.trim();
    // Accept either a raw Peer ID or a shared friend link (cchat://friend/<id>).
    const m = id.match(/^cchat:\/\/friend\/([0-9a-fA-F]+)/);
    if (m) id = m[1];
    if (!id || busy) return;
    setBusy(true);
    if (await addByPeerId(id)) setPeerIdInput('');
    setBusy(false);
  };

  const respond = async (peerId: string, accept: boolean) => {
    try {
      await api.respondFriend(peerId, accept);
      refreshFriends();
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  // Deleting a friend is destructive (the peer is notified and removes us on
  // their side too), so it always goes through a confirmation dialog.
  const remove = async (peerId: string) => {
    const ok = await confirm(t('friends.confirmRemove'), {
      title: t('friends.removeFriend'),
      kind: 'warning',
    });
    if (!ok) return;
    try {
      await api.removeFriend(peerId);
      refreshFriends();
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  return (
    <div className="flex-1 flex flex-col min-h-0">
      {/* Add friend */}
      <div className="p-3 border-b">
        <button
          className="btn-primary w-full text-sm"
          onClick={() => {
            setShowAdd((v) => !v);
            refreshDiscovered();
          }}
        >
          ＋ {t('friends.addFriend')}
        </button>
        {showAdd && (
          <div className="mt-3 space-y-3">
            {/* LAN-discovered devices: avatar, nickname, PeerID, one-click add */}
            <div className="space-y-1">
              <h3 className="text-[11px] font-semibold text-text-secondary uppercase tracking-wide px-0.5">
                📡 {t('friends.lanDevices')}
              </h3>
              {lanDevices.length === 0 ? (
                <p className="text-[11px] text-text-secondary px-0.5 py-1 leading-relaxed">
                  {t('friends.lanScanning')}
                </p>
              ) : (
                lanDevices.map((p) => (
                  <div
                    key={p.peer_id}
                    className="flex items-center gap-2.5 px-2 py-2 rounded-lg hover:bg-surface-alt transition-colors"
                  >
                    <Avatar
                      type={p.avatar_type}
                      data={p.avatar_data}
                      name={p.username || p.peer_id.slice(0, 8)}
                      size={32}
                    />
                    <div className="min-w-0 flex-1">
                      <div className="text-sm font-medium truncate">
                        {p.username || t('friends.lanUnknownDevice')}
                      </div>
                      <div className="text-[11px] text-text-secondary font-mono truncate">
                        {p.peer_id.slice(0, 16)}…
                      </div>
                    </div>
                    <button
                      className="shrink-0 px-2 py-1 rounded-lg bg-primary/10 text-primary hover:bg-primary/20 text-xs font-medium transition-colors disabled:opacity-50"
                      disabled={addingPeer === p.peer_id}
                      onClick={async () => {
                        setAddingPeer(p.peer_id);
                        await addByPeerId(p.peer_id);
                        setAddingPeer('');
                      }}
                    >
                      {addingPeer === p.peer_id ? '…' : `＋ ${t('friends.add')}`}
                    </button>
                  </div>
                ))
              )}
            </div>
            {/* Manual peer id */}
            <div className="flex gap-1.5">
              <input
                className="input-field text-xs flex-1"
                placeholder={t('friends.peerIdPlaceholder')}
                value={peerIdInput}
                onChange={(e) => setPeerIdInput(e.target.value)}
                onKeyDown={(e) => e.key === 'Enter' && addById()}
              />
              <button className="btn-secondary text-xs shrink-0" onClick={addById} disabled={busy}>
                {t('friends.sendRequest')}
              </button>
            </div>
            <p className="text-[11px] text-text-secondary leading-relaxed">{t('friends.enterPeerId')}</p>
            {profile?.peer_id && (
              <div className="flex gap-1.5">
                <button
                  className="btn-secondary text-xs flex-1"
                  onClick={async () => {
                    try {
                      await api.copyText(profile.peer_id);
                      showToast(t('common.copied'), 'ok');
                    } catch (e) {
                      showToast(String(e), 'err');
                    }
                  }}
                >
                  {t('friends.copyMyId')}
                </button>
                <button
                  className="btn-secondary text-xs flex-1"
                  onClick={async () => {
                    try {
                      await api.copyText(`cchat://friend/${profile.peer_id}`);
                      showToast(t('friends.shareLinkCopied'), 'ok');
                    } catch (e) {
                      showToast(String(e), 'err');
                    }
                  }}
                >
                  {t('friends.copyShareLink')}
                </button>
              </div>
            )}
          </div>
        )}
      </div>

      <div className="flex-1 overflow-y-auto p-2">
        {/* Incoming requests */}
        {incoming.length > 0 && (
          <div className="mb-2">
            <h3 className="text-[11px] font-semibold text-text-secondary uppercase tracking-wide px-2 py-1.5">
              {t('friends.pendingRequests')}
            </h3>
            {incoming.map((f) => (
              <div key={f.peer_id} className="flex items-center gap-2 px-2 py-1.5">
                <Avatar type={f.avatar_type} data={f.avatar_data} name={f.username} size={32} />
                <span className="text-sm flex-1 truncate">{f.username}</span>
                <button
                  className="w-7 h-7 rounded-lg bg-green-500/15 text-green-600 hover:bg-green-500/25 text-sm transition-colors"
                  onClick={() => respond(f.peer_id, true)}
                >
                  ✓
                </button>
                <button
                  className="w-7 h-7 rounded-lg bg-red-500/10 text-red-500 hover:bg-red-500/20 text-sm transition-colors"
                  onClick={() => respond(f.peer_id, false)}
                >
                  ✕
                </button>
              </div>
            ))}
          </div>
        )}

        {/* Friend list */}
        {accepted.length === 0 && incoming.length === 0 ? (
          <div className="mx-auto mt-8 max-w-[15rem] space-y-2 px-4 text-left text-xs leading-relaxed text-text-secondary">
            <p className="text-center font-medium text-text-primary/80">{t('friends.emptyTitle')}</p>
            <p>1️⃣ {t('friends.emptyStep1')}</p>
            <p>2️⃣ {t('friends.emptyStep2')}</p>
            <p>3️⃣ {t('friends.emptyStep3')}</p>
          </div>
        ) : (
          accepted.map((f) => (
            <div
              key={f.peer_id}
              className="group flex items-center gap-2.5 px-2 py-2 rounded-lg hover:bg-surface-alt cursor-pointer transition-colors"
              onClick={() =>
                openChat({ id: f.peer_id, type: 'direct', name: f.username })
              }
            >
              <Avatar type={f.avatar_type} data={f.avatar_data} name={f.username} size={36} />
              <span className="text-sm flex-1 truncate">{f.username}</span>
              <button
                className={`shrink-0 w-6 h-6 rounded-md text-xs transition-all hover:bg-primary/10 ${
                  pinnedChats.includes(f.peer_id)
                    ? 'opacity-100 text-primary'
                    : 'opacity-0 group-hover:opacity-100 text-text-secondary'
                }`}
                title={pinnedChats.includes(f.peer_id) ? t('chat.unpin') : t('chat.pin')}
                onClick={(e) => {
                  e.stopPropagation();
                  togglePinChat(f.peer_id);
                }}
              >
                📌
              </button>
              {f.kind === 'assistant' && (
                <span
                  className="shrink-0 text-[10px] px-1 rounded bg-primary/10 text-primary"
                  title={t('friends.assistantBadge')}
                >
                  {t('friends.assistantBadge')}
                </span>
              )}
              {(unread[f.peer_id] ?? 0) > 0 && (
                <span className="min-w-5 h-5 px-1 rounded-full bg-primary text-white text-[11px] flex items-center justify-center">
                  {unread[f.peer_id]}
                </span>
              )}
              <span
                className={`w-2.5 h-2.5 rounded-full shrink-0 transition-colors ${
                  LINK_DOT[f.link] ?? LINK_DOT.offline
                }`}
                title={t(LINK_KEY[f.link] ?? LINK_KEY.offline)}
                aria-label={t(LINK_KEY[f.link] ?? LINK_KEY.offline)}
              />
              {/* The assistant has no remote process: a "remove friend" would
                  send a request nobody answers, and the row is reseeded on the
                  next launch anyway. Badge it, don't let it be deleted. */}
              {f.kind !== 'assistant' && (
                <button
                  className="opacity-0 group-hover:opacity-100 w-6 h-6 rounded-md hover:bg-red-500/10 text-text-secondary hover:text-red-500 text-xs transition-all"
                  title={t('friends.removeFriend')}
                  onClick={(e) => {
                    e.stopPropagation();
                    remove(f.peer_id);
                  }}
                >
                  ✕
                </button>
              )}
            </div>
          ))
        )}

        {/* Outgoing pending */}
        {outgoing.map((f) => (
          <div key={f.peer_id} className="flex items-center gap-2.5 px-2 py-2 opacity-60">
            <Avatar type={f.avatar_type} data={f.avatar_data} name={f.username || '?'} size={36} />
            <span className="text-xs flex-1 truncate">
              {f.username || <span className="font-mono">{f.peer_id.slice(0, 16)}…</span>}
            </span>
            <span className="text-[11px] text-text-secondary">⏳</span>
          </div>
        ))}
      </div>
    </div>
  );
}
