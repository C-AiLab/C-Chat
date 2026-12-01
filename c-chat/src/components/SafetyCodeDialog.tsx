// 6-digit safety code dialog shown on first contact with a new friend

import { useTranslation } from 'react-i18next';
import { useAppStore } from '../stores/appStore';

export default function SafetyCodeDialog() {
  const { t } = useTranslation();
  const info = useAppStore((s) => s.safetyDialog);
  const close = useAppStore((s) => s.closeSafetyDialog);

  if (!info) return null;

  return (
    <div className="scrim fixed inset-0 bg-black/40 backdrop-blur-sm flex items-center justify-center p-4 z-50">
      <div className="card w-full max-w-sm p-6 text-center">
        <div className="text-4xl mb-2">🔐</div>
        <h2 className="text-lg font-semibold mb-1">{t('safety.title')}</h2>
        <p className="text-sm text-text-secondary mb-4">
          {t('safety.instruction')}
        </p>

        <div className="bg-surface-alt rounded-xl py-5 mb-3">
          <div className="text-4xl font-mono font-bold tracking-[0.3em] text-primary">
            {info.code}
          </div>
        </div>

        <p className="text-xs text-text-secondary mb-5">
          {info.username} · {t('safety.description')}
        </p>

        <button className="btn-primary w-full" onClick={close}>
          {t('common.confirm')}
        </button>
      </div>
    </div>
  );
}
