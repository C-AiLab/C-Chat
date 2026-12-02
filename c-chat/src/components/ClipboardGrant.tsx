import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { api } from '../lib/api';
import { useAppStore } from '../stores/appStore';

/**
 * Card 30: reading the clipboard is not a standing permission.
 *
 * The permission only makes the question possible; what makes a read happen is
 * this button. Pressing it mints one ticket, good for a minute and spendable
 * once — so "allowed" never means "every future copy is readable".
 */
export default function ClipboardGrant({ extId }: { extId: string }) {
  const { t } = useTranslation();
  const showToast = useAppStore((s) => s.showToast);
  const [left, setLeft] = useState(0);

  useEffect(() => {
    if (left <= 0) return;
    const timer = window.setInterval(() => setLeft((n) => Math.max(0, n - 1)), 1000);
    return () => window.clearInterval(timer);
  }, [left]);

  const allow = async () => {
    try {
      const seconds = await api.extClipboardAllowRead(extId);
      setLeft(seconds);
      showToast(t('extensions.clipboardTicket', { s: seconds }), 'ok');
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  return (
    <div className="mt-2 rounded-lg border border-black/5 dark:border-white/10 p-2">
      <div className="flex items-center justify-between gap-2">
        <span className="text-[11px] font-medium">{t('extensions.clipboardTitle')}</span>
        <button className="btn-chip text-[10px] px-2 py-0.5" onClick={() => void allow()}>
          {left > 0
            ? t('extensions.clipboardTicketLeft', { s: left })
            : t('extensions.clipboardAllowOnce')}
        </button>
      </div>
      <p className="text-[10px] text-text-secondary mt-1">{t('extensions.clipboardHint')}</p>
    </div>
  );
}
