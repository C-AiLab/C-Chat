// Account switcher: the avatar bar at the bottom of the sidebar.
//
// Clicking it opens the account list. Switching to another account asks for
// that account's password; when files are mid-transfer a confirm dialog
// warns that the transfer will be interrupted first. The "+ new account"
// row opens the registration panel (nickname / password / avatar only —
// account ids are backend-generated and never shown).

import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { api, type AccountInfo } from '../lib/api';
import { useAppStore } from '../stores/appStore';
import Avatar from './Avatar';
import ChevronDown from './ChevronDown';
import CreateAccountPanel from './CreateAccountPanel';

/** A transfer that would be killed by an account switch. */
function activeTransferCount(): number {
  const transfers = useAppStore.getState().transfers;
  return Object.values(transfers).filter(
    (t) => t.info.status === 'active' || t.info.status === 'accepted',
  ).length;
}

export default function AccountSwitcher() {
  const { t } = useTranslation();
  const profile = useAppStore((s) => s.profile);
  const switching = useAppStore((s) => s.switching);
  const showToast = useAppStore((s) => s.showToast);

  const [open, setOpen] = useState(false);
  const [accounts, setAccounts] = useState<AccountInfo[]>([]);
  const [pending, setPending] = useState<AccountInfo | null>(null);
  const [confirming, setConfirming] = useState<AccountInfo | null>(null);
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [createOpen, setCreateOpen] = useState(false);
  // Delete flow: nickname proves "which row", password proves "whose row".
  const [deleting, setDeleting] = useState<AccountInfo | null>(null);
  const [delPassword, setDelPassword] = useState('');
  const [delNickname, setDelNickname] = useState('');
  const [delBusy, setDelBusy] = useState(false);
  const passwordRef = useRef<HTMLInputElement>(null);

  // Display name is always the nickname — never the internal account id.
  const displayName = (acc: AccountInfo) => acc.username || t('login.accountNotSetup');

  useEffect(() => {
    if (!open) return;
    api
      .listAccounts()
      .then(setAccounts)
      .catch((e) => showToast(String(e), 'err'));
  }, [open, showToast]);

  useEffect(() => {
    if (pending) passwordRef.current?.focus();
  }, [pending]);

  const choose = (acc: AccountInfo) => {
    if (acc.is_active || busy || switching) return;
    // Warn first when a file transfer is in flight.
    if (activeTransferCount() > 0) {
      setConfirming(acc);
      return;
    }
    if (!acc.has_user) {
      // Legacy half-set-up account (no user row): no password to ask for —
      // switch straight to the first-run wizard.
      setBusy(true);
      api
        .switchAccount(acc.account_id, '')
        .catch((e) => showToast(String(e), 'err'))
        .finally(() => setBusy(false));
      return;
    }
    setPending(acc);
    setPassword('');
  };

  const confirmTransferSwitch = () => {
    if (confirming) setPending(confirming);
    setConfirming(null);
    setPassword('');
  };

  const doSwitch = async () => {
    if (!pending || busy || switching) return;
    setBusy(true);
    try {
      // The account-switched event drives the whole UI flow from here
      // (reset + mask → done → re-init / main).
      await api.switchAccount(pending.account_id, password);
      setPending(null);
      setOpen(false);
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  const doDelete = async () => {
    if (!deleting || delBusy) return;
    setDelBusy(true);
    try {
      await api.deleteAccount(deleting.account_id, delPassword, delNickname);
      // Deleting the active account emits account-switched, which resets the
      // whole UI; deleting another one only shrinks this list.
      setDeleting(null);
      setDelPassword('');
      setDelNickname('');
      const list = await api.listAccounts();
      setAccounts(list);
      showToast(t('accounts.deleteDone'), 'ok');
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setDelBusy(false);
    }
  };

  return (
    <div className="relative border-t">
      {/* Bar: current avatar + name + ▾ */}
      <button
        className="w-full p-2.5 flex items-center gap-2.5 hover:bg-surface-alt transition-colors text-left"
        onClick={() => {
          setOpen((v) => !v);
          setPending(null);
          setConfirming(null);
        }}
        disabled={switching}
      >
        <Avatar
          type={profile?.avatar_type}
          data={profile?.avatar_data}
          name={profile?.username}
          size={30}
        />
        <div className="min-w-0 flex-1">
          <div className="text-sm font-medium truncate">{profile?.username}</div>
          <div className="text-[10px] text-text-secondary truncate">{t('accounts.switchAccount')}</div>
        </div>
        <ChevronDown
          size={14}
          className={`shrink-0 text-text-secondary transition-transform duration-200 ${
            open ? 'rotate-180 text-primary' : ''
          }`}
        />
      </button>

      {open && (
        <>
          <div className="fixed inset-0 z-10" onClick={() => setOpen(false)} />
          <div className="absolute bottom-full left-2 right-2 mb-1.5 z-20 card p-1.5 shadow-xl">
            {accounts.map((acc) => (
              <div key={acc.account_id}>
                {pending?.account_id === acc.account_id ? (
                  /* Inline password form for the pending switch target */
                  <div className="p-2 space-y-2 bg-primary/5 rounded-lg">
                    <div className="text-xs text-text-secondary">
                      {t('accounts.passwordFor', { name: displayName(acc) })}
                    </div>
                    <input
                      ref={passwordRef}
                      type="password"
                      className="input-field text-xs"
                      placeholder={t('login.passwordPlaceholder')}
                      value={password}
                      onChange={(e) => setPassword(e.target.value)}
                      onKeyDown={(e) => e.key === 'Enter' && doSwitch()}
                    />
                    <div className="flex gap-1.5">
                      <button
                        className="btn-secondary flex-1 text-xs py-1.5"
                        onClick={() => setPending(null)}
                      >
                        {t('common.cancel')}
                      </button>
                      <button
                        className="btn-primary flex-1 text-xs py-1.5"
                        onClick={doSwitch}
                        disabled={busy || switching}
                      >
                        {busy || switching ? t('common.loading') : t('accounts.switchTo')}
                      </button>
                    </div>
                  </div>
                ) : deleting?.account_id === acc.account_id ? (
                  /* Delete confirmation: consequences first, then two proofs */
                  <div className="m-1 p-2.5 rounded-lg bg-red-500/10 border border-red-500/30 space-y-2">
                    <div className="text-xs font-semibold text-red-500">
                      {t('accounts.deleteTitle', { name: displayName(acc) })}
                    </div>
                    <ul className="text-[11px] text-text-secondary leading-relaxed space-y-0.5 list-disc pl-4">
                      <li>{t('accounts.deleteWhat1')}</li>
                      <li>{t('accounts.deleteWhat2')}</li>
                      <li>{t('accounts.deleteWhat3')}</li>
                    </ul>
                    {acc.is_active && (
                      <p className="text-[11px] text-amber-600 leading-relaxed">
                        {t('accounts.deleteActiveWarning')}
                      </p>
                    )}
                    {acc.is_active && activeTransferCount() > 0 && (
                      <p className="text-[11px] text-red-500 leading-relaxed">
                        {t('accounts.transferWarning', { count: activeTransferCount() })}
                      </p>
                    )}
                    <p className="text-[11px] text-text-secondary leading-relaxed">
                      {t('accounts.deleteBackupHint')}
                    </p>
                    <input
                      type="password"
                      className="input-field text-xs"
                      placeholder={t('login.passwordPlaceholder')}
                      value={delPassword}
                      onChange={(e) => setDelPassword(e.target.value)}
                    />
                    <input
                      className="input-field text-xs"
                      placeholder={t('accounts.deleteTypeName', { name: displayName(acc) })}
                      value={delNickname}
                      onChange={(e) => setDelNickname(e.target.value)}
                    />
                    <div className="flex gap-1.5">
                      <button
                        className="btn-secondary flex-1 text-xs py-1.5"
                        onClick={() => {
                          setDeleting(null);
                          setDelPassword('');
                          setDelNickname('');
                        }}
                      >
                        {t('common.cancel')}
                      </button>
                      <button
                        className="btn-primary flex-1 text-xs py-1.5 !bg-red-500"
                        onClick={doDelete}
                        disabled={delBusy || delPassword.length === 0 || delNickname.trim().length === 0}
                      >
                        {delBusy ? t('common.loading') : t('accounts.deleteConfirm')}
                      </button>
                    </div>
                  </div>
                ) : (
                  <div className="relative group/row">
                  <button
                    className={`w-full flex items-center gap-2.5 pl-2 pr-7 py-2 rounded-lg transition-colors text-left ${
                      acc.is_active ? 'opacity-60 cursor-default' : 'hover:bg-surface-alt'
                    }`}
                    onClick={() => choose(acc)}
                  >
                    <Avatar
                      type={acc.avatar_type ?? ''}
                      data={acc.avatar_data ?? ''}
                      name={displayName(acc)}
                      size={28}
                    />
                    <div className="min-w-0 flex-1">
                      <div className="text-sm font-medium truncate">{displayName(acc)}</div>
                      {!acc.has_user && (
                        <div className="text-[11px] text-text-secondary truncate">
                          {t('login.accountNotSetup')}
                        </div>
                      )}
                    </div>
                    {acc.is_active ? (
                      <span className="text-[10px] text-green-600 shrink-0">✓</span>
                    ) : (
                      <span className="text-xs text-primary shrink-0">⇄</span>
                    )}
                  </button>
                  {/* Delete is offered only when another account would remain:
                      an app with no account cannot start. */}
                  {accounts.length > 1 && (
                    <button
                      className="absolute right-1 top-1/2 -translate-y-1/2 text-[11px] px-1 rounded
                                 opacity-0 group-hover/row:opacity-100 focus:opacity-100
                                 hover:bg-red-500/10"
                      title={t('accounts.delete')}
                      onClick={() => {
                        setPending(null);
                        setConfirming(null);
                        setDeleting(acc);
                        setDelPassword('');
                        setDelNickname('');
                      }}
                    >
                      🗑
                    </button>
                  )}
                  </div>
                )}

                {/* Transfer-in-progress confirmation */}
                {confirming?.account_id === acc.account_id && (
                  <div className="mx-1.5 mt-1.5 mb-1 p-2.5 rounded-lg bg-red-500/10 border border-red-500/30 space-y-2">
                    <p className="text-xs text-red-500 leading-relaxed">
                      {t('accounts.transferWarning', { count: activeTransferCount() })}
                    </p>
                    <div className="flex gap-1.5">
                      <button
                        className="btn-secondary flex-1 text-xs py-1.5"
                        onClick={() => setConfirming(null)}
                      >
                        {t('common.cancel')}
                      </button>
                      <button
                        className="btn-primary flex-1 text-xs py-1.5 !bg-red-500"
                        onClick={confirmTransferSwitch}
                      >
                        {t('common.confirm')}
                      </button>
                    </div>
                  </div>
                )}
              </div>
            ))}

            {/* Registration: nickname + password + avatar only */}
            <button
              className="mt-1 w-full rounded-lg border-t px-2 py-2 text-left text-sm text-primary transition-colors hover:bg-surface-alt"
              onClick={() => {
                setOpen(false);
                setPending(null);
                setConfirming(null);
                setCreateOpen(true);
              }}
            >
              ＋ {t('login.createAccount')}
            </button>
          </div>
        </>
      )}

      {createOpen && <CreateAccountPanel onClose={() => setCreateOpen(false)} />}
    </div>
  );
}
