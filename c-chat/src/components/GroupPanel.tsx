// Group panel: create / join groups, group list with roles, opens the
// group settings modal for management actions.

import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { api, type GroupRow } from '../lib/api';
import { useAppStore } from '../stores/appStore';
import GroupSettingsModal from './GroupSettingsModal';

const ROLE_ICON: Record<GroupRow['my_role'], string> = {
  owner: '👑',
  admin: '🛡',
  member: '',
};

export default function GroupPanel() {
  const { t } = useTranslation();
  const groups = useAppStore((s) => s.groups);
  const unread = useAppStore((s) => s.unread);
  const openChat = useAppStore((s) => s.openChat);
  const refreshGroups = useAppStore((s) => s.refreshGroups);
  const showToast = useAppStore((s) => s.showToast);
  const pinnedChats = useAppStore((s) => s.pinnedChats);
  const togglePinChat = useAppStore((s) => s.togglePinChat);

  const sortedGroups = useMemo(
    () =>
      [...groups].sort(
        (a, b) =>
          Number(pinnedChats.includes(b.topic)) - Number(pinnedChats.includes(a.topic)),
      ),
    [groups, pinnedChats],
  );
  const [form, setForm] = useState<'none' | 'create' | 'join'>('none');
  const [nameInput, setNameInput] = useState('');
  const [codeInput, setCodeInput] = useState('');
  const [busy, setBusy] = useState(false);
  const [settingsGroup, setSettingsGroup] = useState<GroupRow | null>(null);

  const create = async () => {
    if (!nameInput.trim() || busy) return;
    setBusy(true);
    try {
      await api.createGroup(nameInput.trim());
      showToast(t('groups.groupCreated'), 'ok');
      setNameInput('');
      setForm('none');
      refreshGroups();
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  const join = async () => {
    if (!codeInput.trim() || busy) return;
    setBusy(true);
    try {
      // The join handshake re-announces until an online member answers (up to 40s).
      await api.joinGroup(codeInput.trim());
      showToast(t('groups.groupJoined'), 'ok');
      setCodeInput('');
      setForm('none');
      refreshGroups();
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex-1 flex flex-col min-h-0">
      <div className="p-3 border-b grid grid-cols-2 gap-1.5">
        <button
          className={`btn-primary text-sm ${form === 'create' ? 'opacity-80' : ''}`}
          onClick={() => setForm(form === 'create' ? 'none' : 'create')}
        >
          ＋ {t('groups.createGroup')}
        </button>
        <button
          className={`btn-secondary text-sm ${form === 'join' ? '!bg-primary/10' : ''}`}
          onClick={() => setForm(form === 'join' ? 'none' : 'join')}
        >
          🔑 {t('groups.joinGroup')}
        </button>
      </div>

      {form !== 'none' && (
        <div className="px-3 py-2.5 border-b">
          {form === 'create' ? (
            <div className="flex gap-1.5">
              <input
                className="input-field text-sm flex-1"
                placeholder={t('groups.groupNamePlaceholder')}
                value={nameInput}
                onChange={(e) => setNameInput(e.target.value)}
                onKeyDown={(e) => e.key === 'Enter' && create()}
                autoFocus
              />
              <button className="btn-primary text-sm shrink-0" onClick={create} disabled={busy}>
                {t('common.confirm')}
              </button>
            </div>
          ) : (
            <div className="flex gap-1.5">
              <input
                className="input-field text-sm flex-1 uppercase tracking-widest font-mono"
                placeholder={t('groups.inviteCodePlaceholder')}
                maxLength={6}
                value={codeInput}
                onChange={(e) => setCodeInput(e.target.value.toUpperCase())}
                onKeyDown={(e) => e.key === 'Enter' && join()}
                autoFocus
              />
              <button className="btn-primary text-sm shrink-0" onClick={join} disabled={busy}>
                {busy ? '…' : t('groups.joinGroup')}
              </button>
            </div>
          )}
        </div>
      )}

      <div className="flex-1 overflow-y-auto p-2">
        {groups.length === 0 ? (
          <div className="mx-auto mt-8 max-w-[15rem] space-y-2 px-4 text-left text-xs leading-relaxed text-text-secondary">
            <p className="text-center font-medium text-text-primary/80">{t('groups.emptyTitle')}</p>
            <p>{t('groups.emptyStep1')}</p>
            <p>{t('groups.emptyStep2')}</p>
          </div>
        ) : (
          sortedGroups.map((g) => (
            <div
              key={g.id}
              className={`group flex items-center gap-2.5 px-2 py-2 rounded-lg hover:bg-surface-alt cursor-pointer transition-colors ${
                g.disbanded ? 'opacity-50' : ''
              }`}
              onClick={() =>
                !g.disbanded &&
                openChat({ id: g.topic, type: 'group', name: g.name, groupId: g.id })
              }
            >
              <div className="w-9 h-9 rounded-xl bg-gradient-to-br from-accent to-primary flex items-center justify-center text-white text-sm font-semibold shrink-0">
                {g.name.charAt(0).toUpperCase()}
              </div>
              <div className="min-w-0 flex-1">
                <div className="text-sm font-medium truncate">
                  {ROLE_ICON[g.my_role] && <span className="mr-1">{ROLE_ICON[g.my_role]}</span>}
                  {g.name}
                  {g.disbanded && (
                    <span className="ml-1.5 text-[10px] text-red-500">
                      {t('groups.disbandedTag')}
                    </span>
                  )}
                </div>
                <div className="text-[11px] text-text-secondary">
                  {t('groups.memberCount', { count: g.member_count })}
                </div>
              </div>
              {(unread[g.topic] ?? 0) > 0 && (
                <span className="min-w-5 h-5 px-1 rounded-full bg-primary text-white text-[11px] flex items-center justify-center">
                  {unread[g.topic]}
                </span>
              )}
              <button
                className={`shrink-0 w-6 h-6 rounded-md text-xs transition-all hover:bg-primary/10 ${
                  pinnedChats.includes(g.topic)
                    ? 'opacity-100 text-primary'
                    : 'opacity-0 group-hover:opacity-100 text-text-secondary'
                }`}
                title={pinnedChats.includes(g.topic) ? t('chat.unpin') : t('chat.pin')}
                onClick={(e) => {
                  e.stopPropagation();
                  togglePinChat(g.topic);
                }}
              >
                📌
              </button>
              {!g.disbanded && (
                <button
                  className="opacity-0 group-hover:opacity-100 w-6 h-6 rounded-md hover:bg-primary/10 text-text-secondary hover:text-primary text-xs transition-all"
                  title={t('groups.groupSettings')}
                  onClick={(e) => {
                    e.stopPropagation();
                    setSettingsGroup(g);
                  }}
                >
                  ⚙
                </button>
              )}
            </div>
          ))
        )}
      </div>

      {settingsGroup && (
        <GroupSettingsModal
          group={settingsGroup}
          onClose={() => {
            setSettingsGroup(null);
            refreshGroups();
          }}
        />
      )}
    </div>
  );
}
