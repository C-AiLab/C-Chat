// Developer-mode message telemetry panel.
//
// Opened from the hover action bar's ℹ entry (dev mode only). A dark
// terminal-style sidebar slides in from the right showing the wire metadata
// the Rust pipeline recorded for this message: transport (LAN / direct P2P /
// N0 relay / gossip), ciphertext size, write→ack latency and the encryption
// suite. Read-only; Esc or a click on the backdrop closes it.
//
// Data comes from an in-memory FIFO cache on the backend (1000 entries) —
// only messages that flowed during the current app run have a record.

import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { api, type MessageRow, type MessageTelemetry } from '../lib/api';

/** Peer ids are long hex; terminal panels truncate the middle. */
function shorten(id: string): string {
  if (!id) return '—';
  if (id.length <= 18) return id;
  return `${id.slice(0, 10)}…${id.slice(-6)}`;
}

/** Transport label + terminal color class per wire transport. */
function transportMeta(t: string, t10: (k: string) => string): { label: string; cls: string } {
  switch (t) {
    case 'lan':
      return { label: t10('telemetry.tpLan'), cls: 'text-emerald-400' };
    case 'direct':
      return { label: t10('telemetry.tpDirect'), cls: 'text-sky-400' };
    case 'relay':
      return { label: t10('telemetry.tpRelay'), cls: 'text-amber-400' };
    case 'gossip':
      return { label: t10('telemetry.tpGossip'), cls: 'text-fuchsia-400' };
    case 'queued':
      return { label: t10('telemetry.tpQueued'), cls: 'text-zinc-500' };
    default:
      return { label: t10('telemetry.tpUnknown'), cls: 'text-zinc-500' };
  }
}

function Row({ k, children }: { k: string; children: React.ReactNode }) {
  return (
    <div className="flex items-baseline justify-between gap-3 py-1">
      <span className="text-zinc-500 shrink-0">{k}</span>
      <span className="text-zinc-200 text-right break-all min-w-0">{children}</span>
    </div>
  );
}

export default function TelemetryPanel({
  msg,
  onClose,
}: {
  msg: MessageRow;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const [tel, setTel] = useState<MessageTelemetry | null>(null);
  const [loaded, setLoaded] = useState(false);

  // Esc closes (native listener fires even while the panel holds focus).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  useEffect(() => {
    let alive = true;
    setTel(null);
    setLoaded(false);
    // Legacy rows (pre-recall era) carry no msg_id — nothing to look up.
    if (!msg.msg_id) {
      setLoaded(true);
      return;
    }
    api
      .getMessageTelemetry(msg.msg_id)
      .then((r) => {
        if (alive) setTel(r ?? null);
      })
      .catch(() => {
        /* backend error → not recorded */
      })
      .finally(() => {
        if (alive) setLoaded(true);
      });
    return () => {
      alive = false;
    };
  }, [msg.msg_id, msg.id]);

  const tp = tel ? transportMeta(tel.transport, t) : null;

  return (
    <div className="fixed inset-0 z-[60]" role="dialog" aria-modal="true">
      {/* Backdrop: click-to-close; the panel itself stops propagation */}
      <div className="scrim absolute inset-0 bg-black/40" onClick={onClose} />
      <aside
        className="absolute right-0 top-0 h-full w-80 max-w-[85vw] overflow-y-auto
                   bg-[#0b0f14] border-l border-zinc-800 shadow-2xl
                   font-mono text-[11px] leading-relaxed
                   telemetry-in"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div className="sticky top-0 z-10 flex items-center justify-between gap-2
                        bg-[#0b0f14]/95 border-b border-zinc-800 px-3 py-2.5">
          <span className="text-emerald-400 select-none">$ {t('telemetry.title')}</span>
          <button
            className="text-zinc-500 hover:text-zinc-200 transition-colors px-1"
            aria-label={t('common.close')}
            onClick={onClose}
          >
            ✕
          </button>
        </div>

        <div className="p-3 space-y-4">
          {/* ── basic ── */}
          <section>
            <h4 className="text-zinc-500 border-b border-zinc-800 pb-1 mb-1 select-none">
              -- {t('telemetry.basic')} --
            </h4>
            <Row k="Message ID">
              <span className="text-zinc-400">{msg.msg_id || '—'}</span>
            </Row>
            <Row k="Direction">
              {tel ? (
                <span className={tel.direction === 'sent' ? 'text-sky-400' : 'text-emerald-400'}>
                  {tel.direction === 'sent' ? t('telemetry.sent') : t('telemetry.received')}
                </span>
              ) : (
                '—'
              )}
            </Row>
            <Row k="Sender">
              <span title={tel?.sender ?? msg.sender_peer_id} className="cursor-help">
                {tel ? shorten(tel.sender) : shorten(msg.sender_peer_id)}
              </span>
            </Row>
            <Row k="Receiver">
              <span
                title={tel?.receiver ?? msg.chat_id}
                className="cursor-help"
              >
                {tel ? shorten(tel.receiver) : shorten(msg.chat_id)}
              </span>
            </Row>
            <Row k="Timestamp">
              <span className="text-zinc-400">{msg.timestamp || '—'}</span>
            </Row>
          </section>

          {/* ── network / encryption ── */}
          <section>
            <h4 className="text-zinc-500 border-b border-zinc-800 pb-1 mb-1 select-none">
              -- {t('telemetry.network')} --
            </h4>
            <Row k="Transport">
              {tp ? (
                <span className={tp.cls}>{tp.label}</span>
              ) : (
                <span className="text-zinc-600">—</span>
              )}
            </Row>
            <Row k="Size">
              {tel ? (
                <span className="text-amber-300/90">
                  {tel.size_bytes.toLocaleString()} B
                </span>
              ) : (
                '—'
              )}
            </Row>
            <Row k="Latency">
              {tel?.latency_ms != null ? (
                <span className={tel.latency_ms < 100 ? 'text-emerald-400' : 'text-amber-400'}>
                  {tel.latency_ms} ms
                </span>
              ) : (
                <span className="text-zinc-600">—</span>
              )}
            </Row>
            <Row k="Encryption">
              {tel ? (
                <span className="text-emerald-400">{tel.encryption}</span>
              ) : (
                '—'
              )}
            </Row>
          </section>

          {/* No record hint */}
          {loaded && !tel && (
            <p className="text-zinc-600 border-t border-zinc-800 pt-3 whitespace-pre-line">
              {t('telemetry.notRecorded')}
            </p>
          )}
        </div>
      </aside>
    </div>
  );
}
