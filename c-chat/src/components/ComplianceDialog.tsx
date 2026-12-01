// First-launch compliance dialog — must be accepted before any use

import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { api } from '../lib/api';
import { useAppStore } from '../stores/appStore';

export default function ComplianceDialog() {
  const { t } = useTranslation();
  const [agreed, setAgreed] = useState(false);
  const [busy, setBusy] = useState(false);

  const handleAccept = async () => {
    setBusy(true);
    try {
      await api.acceptCompliance();
      const boot = await api.getBootstrap();
      useAppStore.getState().setStage(boot.user_exists ? 'login' : 'setup');
    } catch (e) {
      console.error(e);
    } finally {
      setBusy(false);
    }
  };

  const items = [
    { title: t('compliance.item1Title'), body: t('compliance.item1Body') },
    { title: t('compliance.item2Title'), body: t('compliance.item2Body') },
    { title: t('compliance.item3Title'), body: t('compliance.item3Body') },
    { title: t('compliance.item4Title'), body: t('compliance.item4Body') },
    { title: t('compliance.item5Title'), body: t('compliance.item5Body') },
  ];

  return (
    <div className="fixed inset-0 bg-surface-alt flex items-center justify-center p-4">
      <div className="card w-full max-w-lg flex flex-col max-h-[85vh]">
        <div className="px-6 pt-6 pb-4 border-b">
          <div className="flex items-center gap-3">
            <div className="w-10 h-10 rounded-xl bg-gradient-to-br from-primary to-accent flex items-center justify-center text-white text-xl">
              💬
            </div>
            <div>
              <h1 className="text-lg font-semibold">{t('compliance.title')}</h1>
              <p className="text-sm text-text-secondary">{t('compliance.subtitle')}</p>
            </div>
          </div>
        </div>

        <div className="px-6 py-4 overflow-y-auto flex-1 space-y-4">
          {items.map((item, i) => (
            <div key={i} className="flex gap-3">
              <span className="w-6 h-6 rounded-full bg-primary/10 text-primary text-xs font-semibold flex items-center justify-center shrink-0 mt-0.5">
                {i + 1}
              </span>
              <div>
                <h3 className="font-medium text-sm">{item.title}</h3>
                <p className="text-sm text-text-secondary leading-relaxed">{item.body}</p>
              </div>
            </div>
          ))}
        </div>

        <div className="px-6 py-4 border-t space-y-3">
          <label className="flex items-center gap-2.5 cursor-pointer text-sm">
            <input
              type="checkbox"
              checked={agreed}
              onChange={(e) => setAgreed(e.target.checked)}
              className="w-4 h-4 rounded accent-blue-500"
            />
            {t('compliance.checkboxLabel')}
          </label>
          <button
            className="btn-primary w-full"
            disabled={!agreed || busy}
            onClick={handleAccept}
          >
            {t('compliance.accept')}
          </button>
        </div>
      </div>
    </div>
  );
}
