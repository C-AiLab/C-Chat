// ForwardPicker — pick one conversation to forward a message into.
//
// The list is the user's own side of the address book: accepted friends and
// live groups. There is no server round trip and no stored "recent targets":
// forwarding is a one-shot action, and a stale list would only mislead.
// Clicking a row sends immediately — a two-step "select then confirm" flow
// adds a click without adding a decision.

import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { api, type MessageRow } from '../lib/api';
import { rawError } from '../lib/errorDetail';
import { useScrimClose } from '../lib/scrim';
import { useAppStore } from '../stores/appStore';
import Avatar from './Avatar';

interface Target {
  key: string;
  chatId: string;
  chatType: 'direct' | 'group';
  name: string;
  sub: string;
  avatarType: string;
  avatarData: string;
}

export default function ForwardPicker({
  msg,
  onClose,
}: {
  msg: MessageRow;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const friends = useAppStore((s) => s.friends);
  const groups = useAppStore((s) => s.groups);
  const showToast = useAppStore((s) => s.showToast);
  // 拖选会话名/预览不该把转发框关掉，只有真的点在空白处才关。
  const scrim = useScrimClose(onClose);
  const [query, setQuery] = useState('');
  const [busy, setBusy] = useState<string | null>(null);

  const targets = useMemo<Target[]>(() => {
    const q = query.trim().toLowerCase();
    const list: Target[] = [
      ...groups
        .filter((g) => !g.disbanded)
        .map((g) => ({
          key: `group:${g.topic}`,
          chatId: g.topic,
          chatType: 'group' as const,
          name: g.name,
          sub: t('chat.forwardGroupMembers', { count: g.member_count }),
          avatarType: '',
          avatarData: '',
        })),
      ...friends
        .filter((f) => f.is_accepted)
        .map((f) => ({
          key: `friend:${f.peer_id}`,
          chatId: f.peer_id,
          chatType: 'direct' as const,
          name: f.username,
          sub: '',
          avatarType: f.avatar_type,
          avatarData: f.avatar_data,
        })),
    ];
    if (!q) return list;
    return list.filter((x) => x.name.toLowerCase().includes(q));
  }, [friends, groups, query, t]);

  const send = async (target: Target) => {
    if (busy) return;
    setBusy(target.key);
    try {
      await api.forwardMessage(msg.id, target.chatId, target.chatType);
      showToast(t('chat.forwardDone', { name: target.name }), 'ok');
      onClose();
    } catch (e) {
      const s = rawError(e);
      const humanized = s.includes('forward_text_only')
        ? t('chat.forwardTextOnly')
        : s.includes('forward_recalled')
          ? t('chat.forwardRecalled')
          : '';
      showToast(humanized || s, 'err', undefined, humanized ? s : undefined);
    } finally {
      setBusy(null);
    }
  };

  return (
    <div
      className="scrim fixed inset-0 bg-black/40 backdrop-blur-sm flex items-center justify-center p-4 z-40"
      {...scrim}
    >
      <div
        className="card w-full max-w-sm max-h-[75vh] flex flex-col overflow-hidden"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="px-4 py-3 border-b flex items-center justify-between shrink-0">
          <div className="min-w-0">
            <h2 className="text-sm font-semibold">{t('chat.forwardTitle')}</h2>
            <p className="text-[11px] text-text-secondary truncate">
              {(msg.content ?? '').slice(0, 60)}
            </p>
          </div>
          <button
            className="w-8 h-8 rounded-lg hover:bg-surface-alt flex items-center justify-center shrink-0"
            onClick={onClose}
          >
            ✕
          </button>
        </div>

        <div className="px-4 pt-3 shrink-0">
          <input
            className="input-field text-sm"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t('chat.forwardSearch')}
            autoFocus
          />
        </div>

        <div className="flex-1 overflow-y-auto p-2">
          {targets.length === 0 ? (
            <p className="text-[12px] text-text-secondary text-center py-8">
              {t('chat.forwardEmpty')}
            </p>
          ) : (
            targets.map((target) => (
              <button
                key={target.key}
                className="w-full flex items-center gap-3 px-2 py-2 rounded-lg hover:bg-surface-alt text-left disabled:opacity-50"
                disabled={busy !== null}
                onClick={() => void send(target)}
              >
                <Avatar
                  type={target.avatarType}
                  data={target.avatarData}
                  name={target.name}
                  size={34}
                />
                <div className="min-w-0">
                  <div className="text-sm truncate">{target.name}</div>
                  {target.sub ? (
                    <div className="text-[11px] text-text-secondary truncate">{target.sub}</div>
                  ) : null}
                </div>
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
