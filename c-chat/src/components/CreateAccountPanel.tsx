// Full-screen "new account" panel — the visual sibling of the borderless
// Login page (same airy, card-less language).
//
// Registration asks exactly three things: nickname (any language), password
// and avatar. The internal account id (the profiles/<id>/ folder name) is
// generated randomly by the backend and is never shown or typed here. On
// submit the panel creates the account and hot-switches to it; the
// account-switched event then lands the user straight in the chat (the
// backend auto-logs-in, no second password prompt).

import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { open } from '@tauri-apps/plugin-dialog';
import { readFile } from '@tauri-apps/plugin-fs';
import { api } from '../lib/api';
import { useAppStore } from '../stores/appStore';
import Avatar from './Avatar';
import PixelArtEditor from './PixelArtEditor';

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

export default function CreateAccountPanel({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation();
  const showToast = useAppStore((s) => s.showToast);
  const switching = useAppStore((s) => s.switching);

  const [nickname, setNickname] = useState('');
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);

  const [avatarTab, setAvatarTab] = useState<'pixel' | 'upload'>('pixel');
  const [pixel, setPixel] = useState<string>(JSON.stringify(Array(64).fill('')));
  const [image, setImage] = useState('');

  // The moment the backend starts switching, the global switch mask takes
  // over — this panel hands control back to the event flow.
  useEffect(() => {
    if (switching) onClose();
  }, [switching, onClose]);

  // Escape closes the panel.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && onClose();
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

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
      setImage(await resizeToDataUrl(`data:${mime};base64,${btoa(binary)}`));
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const submit = async () => {
    if (busy || switching) return;
    const name = nickname.trim();
    if (name.length < 2 || name.length > 20) {
      setError(t('createAccount.errNickname'));
      return;
    }
    if (password.length < 6) {
      setError(t('createAccount.errPassword'));
      return;
    }
    if (password !== confirm) {
      setError(t('setup.passwordMismatch'));
      return;
    }
    setBusy(true);
    setError('');
    try {
      const avatarType = avatarTab === 'upload' && image ? 'image' : 'pixel';
      const avatarData = avatarTab === 'upload' && image ? image : pixel;
      const info = await api.createAccount(name, password, avatarType, avatarData);
      // Hot-switch to the fresh account; the account-switched event drives
      // the rest (mask → done with profile → main). Never logged locally.
      await api.switchAccount(info.account_id, password);
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  };

  const preview =
    avatarTab === 'upload' && image
      ? { type: 'image', data: image }
      : { type: 'pixel', data: pixel };

  return (
    <div className="fixed inset-0 z-40 overflow-y-auto bg-surface-alt">
      {/* Ambient glow, matching the login page */}
      <div
        aria-hidden
        className="pointer-events-none absolute left-1/2 top-1/3 h-[26rem] w-[26rem] -translate-x-1/2 -translate-y-1/2 rounded-full bg-primary/[0.07] blur-[110px] dark:bg-primary/[0.13]"
      />

      <div className="relative flex min-h-full items-center justify-center px-6 py-10">
        <div className="w-full max-w-sm">
          {/* Back */}
          <button
            className="absolute top-5 left-5 flex items-center gap-1 rounded-full px-3 py-1.5
                       text-sm text-text-secondary transition-colors hover:bg-surface hover:text-text"
            onClick={onClose}
          >
            ← {t('common.back')}
          </button>

          <div className="flex flex-col items-center">
            <Avatar type={preview.type} data={preview.data} name={nickname} size={88} />
            <h1 className="mt-6 text-3xl font-bold tracking-tight text-text">
              {t('createAccount.title')}
            </h1>
            <p className="mt-1.5 text-sm text-text-secondary">{t('createAccount.subtitle')}</p>
          </div>

          {/* Avatar picker */}
          <div className="mt-6 flex flex-col items-center">
            <div className="inline-flex rounded-full border border-border bg-surface p-1">
              {(['pixel', 'upload'] as const).map((tab) => (
                <button
                  key={tab}
                  className={`rounded-full px-4 py-1.5 text-xs font-medium transition-colors ${
                    avatarTab === tab ? 'bg-primary text-white' : 'text-text-secondary hover:text-text'
                  }`}
                  onClick={() => setAvatarTab(tab)}
                >
                  {tab === 'pixel' ? t('setup.pixelDraw') : t('setup.avatarUpload')}
                </button>
              ))}
            </div>
            {avatarTab === 'pixel' ? (
              <div className="mt-4 flex flex-col items-center">
                <p className="mb-2 text-xs text-text-secondary">{t('setup.pixelDrawHint')}</p>
                <PixelArtEditor value={pixel} onChange={setPixel} />
              </div>
            ) : (
              <button className="btn-secondary mt-4 text-sm" onClick={uploadImage}>
                {image ? '✓ ' + t('files.selectFile') : t('files.selectFile')}
              </button>
            )}
          </div>

          {/* Nickname / password — underline-style inputs, no boxes */}
          <div className="mt-6 space-y-5">
            <input
              className="w-full select-text border-0 border-b border-border bg-transparent py-2.5
                         text-base text-text outline-none transition-colors
                         placeholder:text-text-secondary/60 focus:border-primary"
              placeholder={t('createAccount.nicknamePlaceholder')}
              value={nickname}
              maxLength={20}
              autoFocus
              onChange={(e) => setNickname(e.target.value)}
            />
            <input
              type="password"
              className="w-full select-text border-0 border-b border-border bg-transparent py-2.5
                         text-base text-text outline-none transition-colors
                         placeholder:text-text-secondary/60 focus:border-primary"
              placeholder={t('createAccount.passwordPlaceholder')}
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
            <input
              type="password"
              className="w-full select-text border-0 border-b border-border bg-transparent py-2.5
                         text-base text-text outline-none transition-colors
                         placeholder:text-text-secondary/60 focus:border-primary"
              placeholder={t('createAccount.confirmPlaceholder')}
              value={confirm}
              onChange={(e) => setConfirm(e.target.value)}
              onKeyDown={(e) => e.key === 'Enter' && submit()}
            />
            {error && <p className="text-sm text-red-500">{error}</p>}
          </div>

          <button
            className="mt-6 w-full rounded-full bg-primary py-3 font-medium text-white
                       transition-all duration-200 hover:bg-primary/90 hover:shadow-lg hover:shadow-primary/30
                       active:scale-[0.98] disabled:cursor-not-allowed disabled:opacity-40"
            onClick={submit}
            disabled={busy || switching || !nickname.trim() || !password}
          >
            {busy || switching ? t('common.loading') : t('createAccount.create')}
          </button>
        </div>
      </div>
    </div>
  );
}
