// Card 37: an `ask` door, answered at the moment it is called.
//
// The Rust side holds the call open while we ask, so this is the one dialog that
// is genuinely blocking a package — which is why it says what the package is
// about to do instead of naming a permission and leaving the user to guess.

import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { api, listenEvent } from '../lib/api';

interface AskTicket {
  id: number;
  plugin: string;
  name: string;
  permission: string;
  risk: string;
  detail: string;
  /** Per-session desktop confirmations never get an "always" shortcut. */
  once_only?: boolean;
}

export default function PermissionAsk() {
  const { t } = useTranslation();
  const [queue, setQueue] = useState<AskTicket[]>([]);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let stop: (() => void) | null = null;
    let dead = false;
    listenEvent<AskTicket>('ext:permission-ask', (ticket) => {
      setQueue((q) => (q.some((x) => x.id === ticket.id) ? q : [...q, ticket]));
    })
      .then((un) => {
        if (dead) un();
        else stop = un;
      })
      .catch(() => {});
    return () => {
      dead = true;
      stop?.();
    };
  }, []);

  const ticket = queue[0];
  if (!ticket) return null;

  const answer = async (verdict: 'allow' | 'always' | 'deny') => {
    setBusy(true);
    try {
      await api.answerPermissionAsk(ticket.id, verdict);
    } catch {
      // The package gave up waiting; the next one in line is still worth asking.
    } finally {
      setBusy(false);
      setQueue((q) => q.filter((x) => x.id !== ticket.id));
    }
  };

  return (
    <div className="scrim fixed inset-0 z-[210] flex items-end sm:items-center justify-center p-4 bg-slate-900/50">
      <div className="card w-full max-w-md p-4 space-y-3">
        <div className="flex items-start gap-2.5">
          <span className="w-8 h-8 rounded-lg bg-gradient-to-br from-primary to-accent text-white text-sm flex items-center justify-center shrink-0">
            🔐
          </span>
          <div className="min-w-0">
            <div className="text-sm font-medium">
              {t('permAsk.title', { name: ticket.name })}
            </div>
            <div className="text-[11px] text-text-secondary mt-0.5">
              {ticket.permission} · {t(`extensions.risk_${ticket.risk}`, { defaultValue: ticket.risk })}
            </div>
          </div>
        </div>

        <p className="text-sm leading-relaxed">{ticket.detail}</p>
        <p className="text-[11px] text-text-secondary">
          {t(ticket.once_only ? 'permAsk.whyOnce' : 'permAsk.why')}
        </p>

        <div className="flex flex-wrap items-center gap-2 pt-1">
          <button
            type="button"
            className="btn-primary text-xs px-3 py-1.5"
            disabled={busy}
            onClick={() => void answer('allow')}
          >
            {t('permAsk.once')}
          </button>
          {!ticket.once_only && (
            <button
              type="button"
              className="btn-chip text-xs px-3 py-1.5"
              disabled={busy}
              onClick={() => void answer('always')}
            >
              {t('permAsk.always')}
            </button>
          )}
          <button
            type="button"
            className="btn-chip text-xs px-3 py-1.5 ml-auto text-text-secondary"
            disabled={busy}
            onClick={() => void answer('deny')}
          >
            {t('permAsk.deny')}
          </button>
        </div>

        {queue.length > 1 && (
          <div className="text-[10px] text-text-secondary">
            {t('permAsk.more', { n: queue.length - 1 })}
          </div>
        )}
      </div>
    </div>
  );
}
