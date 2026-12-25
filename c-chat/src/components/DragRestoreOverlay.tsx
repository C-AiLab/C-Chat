// Global drag-to-restore overlay.
//
// Mounted at the app root so a .ccdata backup can be restored from any page of
// the registration flow (compliance / setup / login). The backend restore
// pipeline is unchanged — this only replaces the interaction entry point.

import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { confirm } from '@tauri-apps/plugin-dialog';
import { api } from '../lib/api';
import { rawError } from '../lib/errorDetail';
import ErrorDetail from './ErrorDetail';

export default function DragRestoreOverlay() {
  const { t } = useTranslation();

  const [overlayVisible, setOverlayVisible] = useState(false);
  const depthRef = useRef(0);

  const [restoreFile, setRestoreFile] = useState<string | null>(null);
  const [restorePw, setRestorePw] = useState('');
  const [restoreBusy, setRestoreBusy] = useState(false);
  const [restoreError, setRestoreError] = useState('');
  const [restoreErrorDetail, setRestoreErrorDetail] = useState('');
  const restoreBusyRef = useRef(false);

  useEffect(() => {
    restoreBusyRef.current = restoreBusy;
  }, [restoreBusy]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let unlistenFocus: (() => void) | undefined;

    const resetDrag = () => {
      depthRef.current = 0;
      setOverlayVisible(false);
    };

    (async () => {
      try {
        unlisten = await getCurrentWindow().onDragDropEvent((event) => {
          const ev = event.payload;
          // Only .ccdata backups trigger the restore overlay — other drops
          // pass through.
          const hasCcdata = 'paths' in ev && ev.paths.some((p) => p.toLowerCase().endsWith('.ccdata'));
          if (ev.type === 'enter') {
            // Counter guards against leave firing repeatedly between children.
            depthRef.current += 1;
            if (hasCcdata) setOverlayVisible(true);
          } else if (ev.type === 'over') {
            // keep the overlay visible
          } else if (ev.type === 'leave') {
            depthRef.current = Math.max(0, depthRef.current - 1);
            if (depthRef.current === 0) setOverlayVisible(false);
          } else if (ev.type === 'drop') {
            depthRef.current = 0;
            setOverlayVisible(false);
            if (restoreBusyRef.current) return; // ignore re-drops while restoring
            const ccdata = ev.paths.find((p) => p.toLowerCase().endsWith('.ccdata'));
            if (ccdata) {
              setRestoreFile(ccdata);
              setRestorePw('');
              setRestoreError('');
              setRestoreErrorDetail('');
            }
            // Non-.ccdata files are silently ignored.
          }
        });
        // Window may lose focus mid-drag (e.g. dragged over another window);
        // reset the overlay so it never gets stuck.
        unlistenFocus = await getCurrentWindow().onFocusChanged(({ payload: focused }) => {
          if (!focused && depthRef.current > 0) resetDrag();
        });
      } catch {
        /* drag-drop unsupported */
      }
    })();

    return () => {
      unlisten?.();
      unlistenFocus?.();
    };
  }, []);

  const cancelRestore = () => {
    api.cancelRestore().catch(() => {});
    setRestoreFile(null);
    setRestoreError('');
    setRestoreErrorDetail('');
  };

  const doRestore = async () => {
    if (!restoreFile || !restorePw || restoreBusy) return;
    setRestoreBusy(true);
    setRestoreError('');
    setRestoreErrorDetail('');
    try {
      let outcome = await api.restoreBackup(restoreFile, restorePw, false);
      if (outcome.status === 'confirm') {
        const ok = await confirm(t('backup.confirmOverwrite'), {
          title: t('backup.confirmOverwriteTitle'),
          kind: 'warning',
        });
        if (!ok) {
          await api.cancelRestore();
          return;
        }
        outcome = await api.restoreBackup(restoreFile, restorePw, true);
      }
      if (outcome.status === 'ready') {
        // Restore only touches data — never auto-login. Restart to apply.
        await api.finishRestore();
      } else {
        setRestoreError(t('backup.restoreFailed'));
      }
    } catch (e) {
      const msg = rawError(e);
      setRestoreError(msg.includes('wrong password') ? t('backup.wrongPassword') : t('backup.restoreFailed'));
      setRestoreErrorDetail(msg);
    } finally {
      setRestoreBusy(false);
    }
  };

  return (
    <>
      {/* Frosted full-screen drop indicator */}
      <div
        className={`fixed inset-0 z-[60] flex items-center justify-center pointer-events-none transition-opacity duration-150 ${
          overlayVisible ? 'opacity-100' : 'opacity-0'
        }`}
        style={{
          backgroundColor: 'rgba(255,255,255,0.7)',
          backdropFilter: 'blur(20px)',
          WebkitBackdropFilter: 'blur(20px)',
        }}
        aria-hidden={!overlayVisible}
      >
        <div className="flex flex-col items-center gap-3">
          <svg
            width="64"
            height="64"
            viewBox="0 0 64 64"
            fill="none"
            stroke="currentColor"
            strokeWidth="2.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            className="text-primary"
          >
            <rect x="12" y="40" width="40" height="16" rx="4" />
            <path d="M32 10v24" />
            <path d="M21 23l11 11 11-11" />
          </svg>
          <span className="text-[11px] text-text-secondary">{t('backup.dropRelease')}</span>
        </div>
      </div>

      {/* Restore password dialog */}
      {restoreFile && (
        <div
          className="scrim fixed inset-0 z-[70] bg-black/40 backdrop-blur-sm flex items-center justify-center p-4"
          onClick={() => {
            if (!restoreBusy) cancelRestore();
          }}
        >
          <div
            className="card w-full max-w-sm p-6 text-center"
            onClick={(e) => e.stopPropagation()}
          >
            <h2 className="text-lg font-bold">{t('backup.dropTitle')}</h2>
            <p className="text-xs text-text-secondary truncate mt-2 mb-4" title={restoreFile}>
              {t('backup.restoredFile')} {restoreFile.split(/[\\/]/).pop()}
            </p>
            <input
              type="password"
              className="input-field text-center text-sm"
              placeholder={t('backup.restorePasswordPlaceholder')}
              value={restorePw}
              onChange={(e) => setRestorePw(e.target.value)}
              onKeyDown={(e) => e.key === 'Enter' && doRestore()}
              autoFocus
            />
            {restoreError && <p className="text-xs text-red-500 mt-2">{restoreError}</p>}
            {restoreErrorDetail && <ErrorDetail detail={restoreErrorDetail} />}
            <div className="flex gap-2 mt-4">
              <button
                className="btn-secondary flex-1"
                onClick={cancelRestore}
                disabled={restoreBusy}
              >
                {t('common.cancel')}
              </button>
              <button
                className="btn-primary flex-1"
                onClick={doRestore}
                disabled={restoreBusy || !restorePw}
              >
                {restoreBusy ? t('common.loading') : t('backup.restore')}
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}