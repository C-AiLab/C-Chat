// First-launch setup: step 1 basic info, step 2 avatar (pixel / upload)

import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { open } from '@tauri-apps/plugin-dialog';
import { readFile } from '@tauri-apps/plugin-fs';
import { api } from '../lib/api';
import { useAppStore } from '../stores/appStore';
import Avatar from '../components/Avatar';
import PixelArtEditor from '../components/PixelArtEditor';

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

export default function Setup() {
  const { t } = useTranslation();
  const setStage = useAppStore((s) => s.setStage);
  const setProfile = useAppStore((s) => s.setProfile);
  const showToast = useAppStore((s) => s.showToast);

  const [step, setStep] = useState(1);
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [error, setError] = useState('');

  const [avatarTab, setAvatarTab] = useState<'pixel' | 'upload'>('pixel');
  const [pixel, setPixel] = useState<string>(JSON.stringify(Array(64).fill('')));
  const [image, setImage] = useState('');
  const [busy, setBusy] = useState(false);

  const nextStep = () => {
    setError('');
    if (username.trim().length < 2 || username.trim().length > 20) {
      setError(t('setup.usernamePlaceholder'));
      return;
    }
    if (password.length < 6) {
      setError(t('setup.passwordPlaceholder'));
      return;
    }
    if (password !== confirm) {
      setError(t('setup.passwordMismatch'));
      return;
    }
    setStep(2);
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
      setImage(await resizeToDataUrl(`data:${mime};base64,${btoa(binary)}`));
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const finish = async () => {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      const avatarType = avatarTab === 'upload' && image ? 'image' : 'pixel';
      const avatarData = avatarTab === 'upload' && image ? image : pixel;
      const profile = await api.setupUser(username.trim(), password, avatarType, avatarData);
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
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const preview =
    avatarTab === 'upload' && image
      ? { type: 'image', data: image }
      : { type: 'pixel', data: pixel };

  return (
    <div className="h-screen overflow-y-auto bg-surface-alt">
      <div className="min-h-full flex items-center justify-center p-4">
        <div className="card w-full max-w-md p-6">
          {/* Header */}
          <div className="text-center mb-4">
            <div className="w-11 h-11 mx-auto rounded-xl bg-gradient-to-br from-primary to-accent flex items-center justify-center text-white text-xl mb-2">
              💬
            </div>
            <h1 className="text-lg font-bold">{t('setup.title')}</h1>
            <p className="text-xs text-text-secondary mt-0.5">{t('setup.subtitle')}</p>
          </div>

          {/* Step indicator */}
          <div className="flex items-center justify-center gap-2 mb-4">
          {[1, 2].map((s) => (
            <div
              key={s}
              className={`h-1.5 rounded-full transition-all ${
                step === s ? 'w-8 bg-primary' : 'w-4 bg-border'
              }`}
            />
          ))}
        </div>

        {step === 1 ? (
          <div className="space-y-4">
            <div>
              <label className="text-sm font-medium block mb-1.5">{t('setup.username')}</label>
              <input
                className="input-field"
                placeholder={t('setup.usernamePlaceholder')}
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                maxLength={20}
                autoFocus
              />
            </div>
            <div>
              <label className="text-sm font-medium block mb-1.5">{t('setup.password')}</label>
              <input
                type="password"
                className="input-field"
                placeholder={t('setup.passwordPlaceholder')}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
            </div>
            <div>
              <label className="text-sm font-medium block mb-1.5">{t('setup.confirmPassword')}</label>
              <input
                type="password"
                className="input-field"
                placeholder={t('setup.confirmPasswordPlaceholder')}
                value={confirm}
                onChange={(e) => setConfirm(e.target.value)}
                onKeyDown={(e) => e.key === 'Enter' && nextStep()}
              />
            </div>
            {error && <p className="text-sm text-red-500">{error}</p>}
            <button className="btn-primary w-full" onClick={nextStep}>
              {t('setup.next')}
            </button>
          </div>
        ) : (
          <div className="space-y-3">
            <div className="flex justify-center">
              <Avatar type={preview.type} data={preview.data} name={username} size={56} />
            </div>
            <div className="grid grid-cols-2 gap-1.5">
              <button
                className={`btn-secondary text-sm ${avatarTab === 'pixel' ? '!bg-primary/10 !border-primary' : ''}`}
                onClick={() => setAvatarTab('pixel')}
              >
                🎨 {t('setup.pixelDraw')}
              </button>
              <button
                className={`btn-secondary text-sm ${avatarTab === 'upload' ? '!bg-primary/10 !border-primary' : ''}`}
                onClick={() => setAvatarTab('upload')}
              >
                🖼 {t('setup.avatarUpload')}
              </button>
            </div>
            {avatarTab === 'pixel' ? (
              <div className="flex flex-col items-center">
                <p className="text-xs text-text-secondary mb-2">{t('setup.pixelDrawHint')}</p>
                <PixelArtEditor value={pixel} onChange={setPixel} />
              </div>
            ) : (
              <button className="btn-secondary w-full" onClick={uploadImage}>
                {image ? '✓ ' + t('files.selectFile') : t('files.selectFile')}
              </button>
            )}
            {error && <p className="text-sm text-red-500">{error}</p>}
            <div className="flex gap-2">
              <button className="btn-secondary flex-1" onClick={() => setStep(1)}>
                {t('common.back')}
              </button>
              <button className="btn-primary flex-1" onClick={finish} disabled={busy}>
                {busy ? t('common.loading') : t('setup.finish')}
              </button>
            </div>
          </div>
        )}
        </div>
      </div>
    </div>
  );
}
