import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { api, type ExtensionFolder } from '../lib/api';
import { useAppStore } from '../stores/appStore';

/**
 * Card 25: the folders one extension may reach.
 *
 * This is the only place a folder path is ever shown — to the user, in their own
 * settings. The extension itself only sees `d1`, `d2`, … so the list stays a
 * list of decisions rather than a list of addresses a package could remember.
 *
 * Card 26: when the write door is on, each row can be upgraded to writable by
 * picking the same folder again — the dialog is the yes, the alias just tells us
 * which row. Downgrading is 「收回」 + hand it over again; no silent narrowing.
 */
export default function FolderGrants({
  extId,
  canWrite = false,
}: {
  extId: string;
  canWrite?: boolean;
}) {
  const { t } = useTranslation();
  const showToast = useAppStore((s) => s.showToast);
  const [folders, setFolders] = useState<ExtensionFolder[]>([]);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    api
      .extFolderList(extId)
      .then((rows) => {
        if (alive) setFolders(rows);
      })
      .catch(() => {
        /* a folder list that cannot be read is simply empty */
      });
    return () => {
      alive = false;
    };
  }, [extId]);

  const add = async () => {
    setBusy(true);
    try {
      const folder = await api.extFolderAdd(extId);
      if (folder) setFolders((prev) => [...prev, folder]);
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  const upgrade = async (alias: string) => {
    setBusy(true);
    try {
      const folder = await api.extFolderMakeWritable(extId, alias);
      if (folder) {
        setFolders((prev) => prev.map((f) => (f.alias === folder.alias ? folder : f)));
        showToast(t('extensions.foldersNowWritable', { name: folder.name }), 'ok');
      }
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  const remove = async (alias: string) => {
    setBusy(true);
    try {
      await api.extFolderRemove(extId, alias);
      setFolders((prev) => prev.filter((f) => f.alias !== alias));
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="mt-2 rounded-lg border border-black/5 dark:border-white/10 p-2">
      <div className="flex items-center justify-between gap-2">
        <span className="text-[11px] font-medium">{t('extensions.foldersTitle')}</span>
        <button
          className="btn-chip text-[10px] px-2 py-0.5"
          onClick={() => void add()}
          disabled={busy || folders.length >= 8}
        >
          {t('extensions.foldersAdd')}
        </button>
      </div>

      {folders.length === 0 ? (
        <p className="text-[10px] text-text-secondary mt-1">{t('extensions.foldersEmpty')}</p>
      ) : (
        <ul className="mt-1 space-y-1">
          {folders.map((f) => (
            <li key={f.alias} className="flex items-center gap-2">
              <span className="text-[10px] text-text-secondary shrink-0">{f.alias}</span>
              <span
                className="text-[11px] truncate min-w-0 flex-1"
                title={f.path}
              >
                {f.path}
              </span>
              <span
                className={`text-[9px] px-1 py-0.5 rounded shrink-0 ${
                  f.mode === 'write'
                    ? 'bg-amber-500/10 text-amber-700 dark:text-amber-400'
                    : 'bg-black/5 dark:bg-white/10 text-text-secondary'
                }`}
              >
                {f.mode === 'write'
                  ? t('extensions.foldersModeWrite')
                  : t('extensions.foldersModeRead')}
              </span>
              {canWrite && f.mode !== 'write' && (
                <button
                  className="text-[10px] text-amber-700 dark:text-amber-400 shrink-0"
                  onClick={() => void upgrade(f.alias)}
                  disabled={busy}
                >
                  {t('extensions.foldersAllowWrite')}
                </button>
              )}
              <button
                className="text-[10px] text-text-secondary hover:text-red-600 dark:hover:text-red-400 shrink-0"
                onClick={() => void remove(f.alias)}
                disabled={busy}
              >
                {t('extensions.foldersRemove')}
              </button>
            </li>
          ))}
        </ul>
      )}

      <p className="text-[10px] text-text-secondary mt-1">{t('extensions.foldersHint')}</p>
    </div>
  );
}
