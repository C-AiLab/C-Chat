// Group settings modal v2: metadata, invite codes, member/role management,
// history policy, disband/leave. Role-gated actions mirror the backend
// permission checks (owner / admin / member).

import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { api, type GroupRow, type InviteCodeRow, type MemberRow } from '../lib/api';
import { useScrimClose } from '../lib/scrim';
import { useAppStore } from '../stores/appStore';

function RoleBadge({ role }: { role: MemberRow['role'] }) {
  const { t } = useTranslation();
  if (role === 'owner') {
    return <span className="text-[10px] px-1.5 py-0.5 rounded bg-amber-500/15 text-amber-600">👑 {t('groups.roleOwner')}</span>;
  }
  if (role === 'admin') {
    return <span className="text-[10px] px-1.5 py-0.5 rounded bg-primary/10 text-primary">{t('groups.roleAdmin')}</span>;
  }
  return null;
}

export default function GroupSettingsModal({
  group,
  onClose,
}: {
  group: GroupRow;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const profile = useAppStore((s) => s.profile);
  const assistantPeer = useAppStore(
    (s) => s.friends.find((f) => f.kind === 'assistant')?.peer_id,
  );
  const refreshGroups = useAppStore((s) => s.refreshGroups);
  const showToast = useAppStore((s) => s.showToast);
  // 选成员名、复制邀请码都不该关掉这个框；只有点在空白处才算。
  const scrim = useScrimClose(onClose);

  const [members, setMembers] = useState<MemberRow[]>([]);
  const [codes, setCodes] = useState<InviteCodeRow[]>([]);
  const [name, setName] = useState(group.name);
  const [announcement, setAnnouncement] = useState(group.announcement);
  const [ttl, setTtl] = useState(24);
  const [maxUses, setMaxUses] = useState(1);
  const [confirmRemove, setConfirmRemove] = useState<MemberRow | null>(null);
  const [confirmDisband, setConfirmDisband] = useState(false);

  const myRole = group.my_role;
  const isAdmin = myRole === 'owner' || myRole === 'admin';
  const isOwner = myRole === 'owner';

  const reload = useCallback(() => {
    api.getGroupMembers(group.id).then(setMembers).catch(() => {});
    if (isAdmin) {
      api.listInviteCodes(group.id).then(setCodes).catch(() => {});
    }
  }, [group.id, isAdmin]);

  useEffect(() => {
    reload();
  }, [reload]);

  const run = async (fn: () => Promise<void>, okMsg?: string) => {
    try {
      await fn();
      showToast(okMsg ?? t('settings.saved'), 'ok');
      reload();
      refreshGroups();
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const saveMeta = () =>
    run(() => api.updateGroupMeta(group.id, name.trim() || undefined, announcement));

  const issue = () =>
    run(async () => {
      await api.issueInviteCode(group.id, ttl, maxUses);
    }, t('groups.codeIssued'));

  const expiredLabel = (c: InviteCodeRow) => {
    if (c.revoked) return t('groups.codeRevoked');
    if (!c.active) return t('groups.codeExpired');
    return t('groups.codeActive');
  };

  // Copy the invite code itself: joining goes through the code-entry UI
  // (no OS deep links to register or clean up).
  const copyInviteCode = async (code: string) => {
    try {
      await navigator.clipboard.writeText(code);
      showToast(t('common.copied'), 'ok');
    } catch {
      /* clipboard unavailable — ignore */
    }
  };

  return (
    <div
      className="scrim fixed inset-0 bg-black/40 backdrop-blur-sm flex items-center justify-center p-4 z-40"
      {...scrim}
    >
      <div
        className="card w-full max-w-lg max-h-[85vh] overflow-y-auto"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="px-6 py-4 border-b flex items-center justify-between">
          <div className="min-w-0">
            <h2 className="text-lg font-semibold truncate">{group.name}</h2>
            <p className="text-[11px] text-text-secondary">
              {t('groups.members')}: {group.member_count} · {t('groups.myRole')}: {t(`groups.role_${myRole}`)}
            </p>
          </div>
          <button
            className="w-8 h-8 rounded-lg hover:bg-surface-alt flex items-center justify-center"
            onClick={onClose}
          >
            ✕
          </button>
        </div>

        <div className="p-6 space-y-6">
          {/* Metadata (admin+) */}
          {isAdmin && (
            <div>
              <h3 className="text-sm font-medium mb-2">{t('groups.metadata')}</h3>
              <input
                className="input-field text-sm mb-2"
                value={name}
                maxLength={40}
                onChange={(e) => setName(e.target.value)}
                placeholder={t('groups.groupNamePlaceholder')}
              />
              <textarea
                className="input-field text-sm resize-none mb-2"
                rows={2}
                value={announcement}
                maxLength={500}
                onChange={(e) => setAnnouncement(e.target.value)}
                placeholder={t('groups.announcementPlaceholder')}
              />
              <button className="btn-primary text-sm" onClick={saveMeta}>
                {t('common.save')}
              </button>
            </div>
          )}

          {/* Invite codes (admin+) */}
          {isAdmin && (
            <div>
              <h3 className="text-sm font-medium mb-2">{t('groups.inviteCodes')}</h3>
              <div className="flex items-center gap-1.5 mb-2">
                <select
                  className="input-field text-xs w-28"
                  value={ttl}
                  onChange={(e) => setTtl(Number(e.target.value))}
                >
                  <option value={1}>{t('groups.ttl1h')}</option>
                  <option value={24}>{t('groups.ttl24h')}</option>
                  <option value={168}>{t('groups.ttl7d')}</option>
                </select>
                <select
                  className="input-field text-xs w-28"
                  value={maxUses}
                  onChange={(e) => setMaxUses(Number(e.target.value))}
                >
                  <option value={1}>{t('groups.uses1')}</option>
                  <option value={5}>{t('groups.uses5')}</option>
                  <option value={1000}>{t('groups.usesMany')}</option>
                </select>
                <button className="btn-primary text-xs" onClick={issue}>
                  ＋ {t('groups.issueCode')}
                </button>
              </div>
              {codes.length === 0 ? (
                <p className="text-xs text-text-secondary">{t('groups.noCodes')}</p>
              ) : (
                <div className="space-y-1.5">
                  {codes.map((c) => (
                    <div key={c.code} className="flex items-center gap-2 text-xs bg-surface-alt rounded-lg px-3 py-2">
                      <span className="font-mono tracking-widest font-semibold">{c.code}</span>
                      <span className={c.active ? 'text-green-500' : 'text-text-secondary'}>
                        {expiredLabel(c)} · {c.used}/{c.max_uses}
                      </span>
                      <span className="text-text-secondary flex-1 truncate">
                        {t('groups.codeExpiresAt')}: {new Date(c.expires_at).toLocaleString()}
                      </span>
                      {c.active && (
                        <button
                          className="shrink-0 text-primary hover:underline whitespace-nowrap"
                          title={t('groups.copyInviteCode')}
                          onClick={() => copyInviteCode(c.code)}
                        >
                          🔗 {t('groups.copyLink')}
                        </button>
                      )}
                      {!c.revoked && (
                        <button
                          className="text-red-500 hover:underline shrink-0"
                          onClick={() => run(() => api.revokeInviteCode(group.id, c.code))}
                        >
                          {t('groups.revoke')}
                        </button>
                      )}
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}

          {/* Members & roles */}
          <div>
            <h3 className="text-sm font-medium mb-2">
              {t('groups.members')} ({members.length})
            </h3>
            <div className="space-y-1">
              {members.map((m) => {
                const isSelf = m.peer_id === profile?.peer_id;
                const targetIsOwner = m.role === 'owner';
                const targetIsAdmin = m.role === 'admin';
                return (
                  <div key={m.peer_id} className="flex items-center gap-2 px-2 py-1.5 rounded-lg hover:bg-surface-alt">
                    <span className="text-sm truncate flex-1">
                      {m.username || t('common.unknown')}
                      {isSelf && <span className="text-text-secondary"> ({t('groups.you')})</span>}
                    </span>
                    <RoleBadge role={m.role} />
                    {!isSelf && isOwner && !targetIsOwner && (
                      <>
                        <button
                          className="text-[11px] text-primary hover:underline"
                          onClick={() =>
                            run(() => api.setMemberRole(group.id, m.peer_id, targetIsAdmin ? 'member' : 'admin'))
                          }
                        >
                          {targetIsAdmin ? t('groups.unsetAdmin') : t('groups.setAdmin')}
                        </button>
                        <button
                          className="text-[11px] text-amber-600 hover:underline"
                          onClick={() =>
                            run(() => api.transferOwnership(group.id, m.peer_id), t('groups.ownerTransferred'))
                          }
                        >
                          {t('groups.transferOwner')}
                        </button>
                      </>
                    )}
                    {!isSelf && !targetIsOwner && (isOwner || (isAdmin && !targetIsAdmin)) && (
                      <button
                        className="text-[11px] text-red-500 hover:underline"
                        onClick={() => setConfirmRemove(m)}
                      >
                        {t('groups.removeMember')}
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
            {/* The assistant joins as itself (its own key signs the Join op), so
                it shows up as an ordinary member that simply never comes
                online. Only offered while it is not already in the roster. */}
            {assistantPeer && !members.some((m) => m.peer_id === assistantPeer) && (
              <button
                className="mt-2 text-[11px] text-primary hover:underline"
                onClick={() =>
                  run(
                    () => api.assistantJoinGroup(group.id),
                    t('assistant.joinedGroup'),
                  )
                }
              >
                {t('assistant.inviteToGroup')}
              </button>
            )}
          </div>
          {isAdmin && (
            <div className="flex items-center justify-between">
              <div>
                <h3 className="text-sm font-medium">{t('groups.historySync')}</h3>
                <p className="text-[11px] text-text-secondary">{t('groups.historySyncHint')}</p>
              </div>
              <button
                className={`w-11 h-6 rounded-full transition-colors relative shrink-0 ${
                  group.history_sync_enabled ? 'bg-primary' : 'bg-border'
                }`}
                onClick={() =>
                  run(() =>
                    api.setHistoryPolicy(group.id, !group.history_sync_enabled, group.history_sync_limit),
                  )
                }
              >
                <span
                  className={`absolute top-0.5 w-5 h-5 rounded-full bg-white shadow transition-all ${
                    group.history_sync_enabled ? 'left-[22px]' : 'left-0.5'
                  }`}
                />
              </button>
            </div>
          )}

          {/* Danger zone */}
          <div className="border-t pt-4 flex gap-2">
            {isOwner ? (
              <button className="btn-secondary text-sm !text-red-500 flex-1" onClick={() => setConfirmDisband(true)}>
                {t('groups.disbandGroup')}
              </button>
            ) : (
              <button
                className="btn-secondary text-sm flex-1"
                onClick={() =>
                  run(async () => {
                    await api.leaveGroup(group.id);
                    onClose();
                  })
                }
              >
                {t('groups.leaveGroup')}
              </button>
            )}
          </div>
        </div>
      </div>

      {/* Remove-member confirmation (with mandatory key-rotation warning) */}
      {confirmRemove && (
        <div className="fixed inset-0 bg-black/50 flex items-center justify-center p-4 z-50">
          <div className="card w-full max-w-sm p-6">
            <h3 className="font-semibold mb-2">{t('groups.removeMember')}</h3>
            <p className="text-sm text-text-secondary mb-4">
              {t('groups.removeMemberWarning')}
            </p>
            <div className="flex gap-2">
              <button className="btn-secondary text-sm flex-1" onClick={() => setConfirmRemove(null)}>
                {t('common.cancel')}
              </button>
              <button
                className="btn-primary text-sm flex-1 !bg-red-500"
                onClick={() => {
                  const target = confirmRemove;
                  setConfirmRemove(null);
                  run(() => api.removeMember(group.id, target.peer_id));
                }}
              >
                {t('common.confirm')}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Disband confirmation */}
      {confirmDisband && (
        <div className="fixed inset-0 bg-black/50 flex items-center justify-center p-4 z-50">
          <div className="card w-full max-w-sm p-6">
            <h3 className="font-semibold mb-2">{t('groups.disbandGroup')}</h3>
            <p className="text-sm text-text-secondary mb-4">{t('groups.disbandConfirm')}</p>
            <div className="flex gap-2">
              <button className="btn-secondary text-sm flex-1" onClick={() => setConfirmDisband(false)}>
                {t('common.cancel')}
              </button>
              <button
                className="btn-primary text-sm flex-1 !bg-red-500"
                onClick={() => {
                  setConfirmDisband(false);
                  run(async () => {
                    await api.disbandGroup(group.id);
                    onClose();
                  });
                }}
              >
                {t('common.confirm')}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
