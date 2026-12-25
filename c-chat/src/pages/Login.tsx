// Login page: unlock the local account with the password.
//
// Visual language: card-less "Apple welcome page" minimalism — an avatar,
// a big `Hello, {name}` greeting with a blue chevron account switcher, a
// fully borderless centered password field and a pill button, floating on
// a quiet surface with a faint ambient glow.
//
// The blue chevron next to the name is the account dropdown trigger:
// while the list is collapsed it points UP; clicking rotates it smoothly
// 180° so it points DOWN while the list expands underneath.
// Picking another account turns the login button into a hot switch, and the
// "+ new account" row opens the registration panel (nickname / password /
// avatar only — the internal account id is backend-generated and never
// shown anywhere on this page).

import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { api, type AccountInfo } from '../lib/api';
import { rawError } from '../lib/errorDetail';
import { useAppStore } from '../stores/appStore';
import Avatar from '../components/Avatar';
import ChevronDown from '../components/ChevronDown';
import CreateAccountPanel from '../components/CreateAccountPanel';
import ErrorDetail from '../components/ErrorDetail';

export default function Login() {
  const { t } = useTranslation();
  const setStage = useAppStore((s) => s.setStage);
  const setProfile = useAppStore((s) => s.setProfile);
  const showToast = useAppStore((s) => s.showToast);
  const switching = useAppStore((s) => s.switching);

  const [username, setUsername] = useState('');
  const [avatarType, setAvatarType] = useState('');
  const [avatarData, setAvatarData] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState('');
  const [errorDetail, setErrorDetail] = useState('');
  const [busy, setBusy] = useState(false);

  // Account dropdown state
  const [accounts, setAccounts] = useState<AccountInfo[]>([]);
  const [dropdownOpen, setDropdownOpen] = useState(false);
  const [selected, setSelected] = useState<AccountInfo | null>(null);
  const [createOpen, setCreateOpen] = useState(false);
  const passwordRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    // Show the stored profile preview (login page only appears when a user exists)
    api
      .getProfile()
      .then((p) => {
        setUsername(p.username);
        setAvatarType(p.avatar_type);
        setAvatarData(p.avatar_data);
      })
      .catch(() => {});
  }, []);

  const openDropdown = async () => {
    if (dropdownOpen) {
      setDropdownOpen(false);
      return;
    }
    setDropdownOpen(true);
    try {
      const list = await api.listAccounts();
      setAccounts(list);
      const active = list.find((a) => a.is_active) ?? null;
      // Keep whatever is currently displayed in sync with the active account.
      setSelected(active);
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const pickAccount = (acc: AccountInfo) => {
    if (!acc.has_user) {
      // Legacy half-set-up account (no user row): no password to ask for —
      // switch straight to the first-run wizard.
      if (busy || switching) return;
      setDropdownOpen(false);
      setBusy(true);
      setError('');
      setErrorDetail('');
      api
        .switchAccount(acc.account_id, '')
        .catch((e) => {
          setError(rawError(e));
          setErrorDetail('');
        })
        .finally(() => setBusy(false));
      return;
    }
    setSelected(acc);
    setDropdownOpen(false);
    setPassword('');
    setError('');
    setErrorDetail('');
    // Preview the selected account (nickname + avatar — never the raw id).
    setUsername(acc.username ?? '');
    setAvatarType(acc.avatar_type ?? '');
    setAvatarData(acc.avatar_data ?? '');
    passwordRef.current?.focus();
  };

  const doLogin = async () => {
    if (!password || busy || switching) return;
    setBusy(true);
    setError('');
    setErrorDetail('');
    try {
      // Another account selected: hot-switch (backend verifies the password,
      // then the account-switched event takes over: mask → done → main).
      if (selected && !selected.is_active) {
        await api.switchAccount(selected.account_id, password);
        return; // event flow continues from here
      }
      const profile = await api.login(password);
      setProfile(profile);
      const store = useAppStore.getState();
      await Promise.all([
        store.refreshFriends(),
        store.refreshGroups(),
        store.refreshAssistantTasks(),
        store.loadDevMode(),
      ]);
      setStage('main');
    } catch (e) {
      const msg = rawError(e);
      if (msg.includes('wrong')) {
        setError(t('login.wrongPassword'));
        setErrorDetail(msg);
      } else {
        setError(msg);
        setErrorDetail('');
      }
    } finally {
      setBusy(false);
    }
  };

  const isSwitch = selected !== null && !selected.is_active;

  return (
    <div className="relative flex h-screen items-center justify-center bg-surface-alt px-6">
      {/* Ambient glow behind the borderless composition */}
      <div
        aria-hidden
        className="pointer-events-none absolute left-1/2 top-1/2 h-[30rem] w-[30rem] -translate-x-1/2 -translate-y-1/2 rounded-full bg-primary/[0.07] blur-[110px] dark:bg-primary/[0.13]"
      />

      {/* Everything sits in one narrow, airy column — no card, no borders */}
      <div className="relative flex w-full max-w-sm flex-col items-center">
        <Avatar
          type={avatarType}
          data={avatarData}
          name={username}
          size={88}
          className="shadow-xl shadow-black/10 ring-1 ring-black/5 dark:shadow-black/40 dark:ring-white/10"
        />

        {/* Greeting + account dropdown trigger */}
        <div className="relative mt-8 flex w-full items-center justify-center gap-1.5">
          <h1
            className="min-w-0 truncate text-4xl font-bold tracking-tight text-text"
            title={username || undefined}
          >
            {t('login.greeting', { name: username || '—' })}
          </h1>
          <button
            aria-label={t('login.chooseAccount')}
            aria-expanded={dropdownOpen}
            title={t('login.chooseAccount')}
            onClick={openDropdown}
            className={`grid h-8 w-8 shrink-0 place-items-center rounded-full text-primary
                        transition-all duration-300 ease-out hover:scale-110 hover:bg-primary/10 active:scale-95 ${
                          dropdownOpen ? '' : 'rotate-180'
                        }`}
          >
            <ChevronDown size={18} />
          </button>

          {dropdownOpen && (
            <>
              <div
                className="scrim fixed inset-0 z-20 bg-black/25 backdrop-blur-[2px] dark:bg-black/45"
                onClick={() => setDropdownOpen(false)}
              />
              <div
                className="dropdown-pop absolute left-1/2 top-full z-30 -translate-x-1/2 mt-4 w-80 max-h-72 overflow-y-auto
                           rounded-2xl border border-border bg-surface p-2 text-left
                           shadow-2xl shadow-black/10 dark:shadow-black/50"
              >
                {accounts.map((acc) => (
                  <button
                    key={acc.account_id}
                    className={`flex w-full items-center gap-2.5 rounded-xl px-2.5 py-2 transition-colors ${
                      selected?.account_id === acc.account_id
                        ? 'bg-primary/10'
                        : 'hover:bg-surface-alt'
                    }`}
                    onClick={() => pickAccount(acc)}
                  >
                    <Avatar
                      type={acc.avatar_type ?? ''}
                      data={acc.avatar_data ?? ''}
                      name={acc.username ?? t('login.accountNotSetup')}
                      size={30}
                    />
                    <div className="min-w-0 flex-1">
                      <div className="text-sm font-medium truncate">
                        {acc.username || t('login.accountNotSetup')}
                      </div>
                    </div>
                    {acc.is_active && (
                      <span className="text-[10px] text-green-600 shrink-0">
                        {t('login.activeAccount')}
                      </span>
                    )}
                  </button>
                ))}

                <button
                  className="mt-1 w-full rounded-xl border-t border-border/70 px-2.5 py-2 text-left text-sm
                             text-primary transition-colors hover:bg-surface-alt"
                  onClick={() => {
                    setDropdownOpen(false);
                    setCreateOpen(true);
                  }}
                >
                  ＋ {t('login.createAccount')}
                </button>
              </div>
            </>
          )}
        </div>

        {/* Password — completely borderless: just a light placeholder and the caret */}
        <input
          ref={passwordRef}
          type="password"
          className="mt-10 w-full select-text border-0 bg-transparent py-2.5 text-center text-lg
                     text-text caret-primary outline-none placeholder:text-text-secondary/60
                     focus:outline-none"
          placeholder={t('login.passwordPlaceholder')}
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          onKeyDown={(e) => e.key === 'Enter' && doLogin()}
          autoFocus
        />
        {error && <p className="mt-3 text-sm text-red-500">{error}</p>}
        {errorDetail && <ErrorDetail detail={errorDetail} />}

        <button
          className="mt-8 w-full rounded-full bg-primary py-3 font-medium text-white
                     transition-all duration-200 hover:bg-primary/90 hover:shadow-lg hover:shadow-primary/30
                     active:scale-[0.98] disabled:cursor-not-allowed disabled:opacity-40"
          onClick={doLogin}
          disabled={busy || switching || !password}
        >
          {busy || switching ? t('common.loading') : isSwitch ? t('login.switchAndLogin') : t('login.login')}
        </button>

        <p className="mt-12 text-xs text-text-secondary/70">🔒 {t('app.tagline')}</p>
      </div>

      {/* Full-screen registration: nickname + password + avatar only */}
      {createOpen && <CreateAccountPanel onClose={() => setCreateOpen(false)} />}
    </div>
  );
}
