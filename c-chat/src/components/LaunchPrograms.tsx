import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { api, type LaunchRun, type LaunchState, type LaunchTarget } from '../lib/api';
import { useAppStore } from '../stores/appStore';

/**
 * 卡 K：外部程序。
 *
 * 这块面板只做一件事：把用户自己登记的程序跑起来，并把过程摆出来给人看。
 * 路径是用户在选择器里亲手挑的；参数是数组，一个元素一个参数，宿主不拼命令行，
 * 也不经过 shell。
 *
 * 「日志」不是装饰：一个启动器拉起的游戏跑三小时，退出码和最后几行输出是唯一
 * 能回答「刚才到底怎么了」的东西。
 */
export default function LaunchPrograms() {
  const { t } = useTranslation();
  const showToast = useAppStore((s) => s.showToast);
  const [state, setState] = useState<LaunchState>({ targets: [], runs: [] });
  const [pending, setPending] = useState<{ path: string; name: string } | null>(null);
  const [argText, setArgText] = useState('');
  const [busy, setBusy] = useState(false);
  const [logOf, setLogOf] = useState<number | null>(null);
  const [logText, setLogText] = useState('');
  const alive = useRef(true);

  const refresh = useCallback(async () => {
    try {
      const next = await api.launchState();
      if (alive.current) setState(next);
    } catch {
      /* 读不到就是空表，不弹错误 */
    }
  }, []);

  useEffect(() => {
    alive.current = true;
    void refresh();
    const timer = window.setInterval(() => void refresh(), 1500);
    return () => {
      alive.current = false;
      window.clearInterval(timer);
    };
  }, [refresh]);

  // 日志跟着跑：打开着某次运行的日志时，每 1.5 秒抓一次尾巴。
  useEffect(() => {
    if (logOf === null) return;
    let stop = false;
    const pull = async () => {
      try {
        const text = await api.launchLog(logOf, 200);
        if (!stop) setLogText(text);
      } catch {
        /* 日志文件还没建好，下一轮再说 */
      }
    };
    void pull();
    const timer = window.setInterval(() => void pull(), 1500);
    return () => {
      stop = true;
      window.clearInterval(timer);
    };
  }, [logOf]);

  const pick = async () => {
    setBusy(true);
    try {
      const picked = await api.launchPick();
      if (picked) {
        setPending(picked);
        setArgText('');
      }
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  const confirmAdd = async () => {
    if (!pending) return;
    setBusy(true);
    try {
      const args = argText
        .split('\n')
        .map((s) => s.trim())
        .filter(Boolean);
      const rows = await api.launchAdd(pending.name, pending.path, args);
      setState((prev) => ({ ...prev, targets: rows }));
      setPending(null);
      setArgText('');
      showToast(t('launch.added', { name: pending.name }), 'ok');
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  const remove = async (target: LaunchTarget) => {
    setBusy(true);
    try {
      const rows = await api.launchRemove(target.id);
      setState((prev) => ({ ...prev, targets: rows }));
      if (logOf !== null) setLogOf(null);
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  const run = async (target: LaunchTarget) => {
    setBusy(true);
    try {
      const runId = await api.launchRun(target.id);
      setLogOf(runId);
      setLogText('');
      void refresh();
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  const stop = async (row: LaunchRun) => {
    try {
      await api.launchStop(row.id);
      void refresh();
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const activeOf = (id: number) => state.runs.find((r) => r.target_id === id && r.running) ?? null;

  return (
    <div>
      <h3 className="text-sm font-medium mb-1">{t('launch.section')}</h3>
      <p className="text-[11px] text-text-secondary mb-2">{t('launch.hint')}</p>

      {state.targets.length === 0 && !pending && (
        <p className="text-[11px] text-text-secondary mb-2">{t('launch.empty')}</p>
      )}

      {state.targets.length > 0 && (
        <ul className="space-y-1.5 mb-2">
          {state.targets.map((target) => {
            const running = activeOf(target.id);
            return (
              <li key={target.id} className="rounded-lg border border-black/5 dark:border-white/10 p-2">
                <div className="flex items-center gap-2">
                  <span className="text-[11px] font-medium truncate min-w-0 shrink-0 max-w-[40%]">
                    {target.name}
                  </span>
                  <span className="text-[10px] text-text-secondary truncate min-w-0 flex-1" title={target.path}>
                    {target.path}
                  </span>
                  {running ? (
                    <span className="text-[9px] px-1 py-0.5 rounded shrink-0 bg-emerald-500/10 text-emerald-700 dark:text-emerald-400">
                      {t('launch.running')}
                    </span>
                  ) : (
                    <span
                      className={`text-[9px] px-1 py-0.5 rounded shrink-0 ${
                        target.last_exit === null
                          ? 'bg-black/5 dark:bg-white/10 text-text-secondary'
                          : target.last_exit === 0
                            ? 'bg-black/5 dark:bg-white/10 text-text-secondary'
                            : 'bg-red-500/10 text-red-600 dark:text-red-400'
                      }`}
                    >
                      {target.last_exit === null
                        ? t('launch.neverRun')
                        : t('launch.exitCode', { code: target.last_exit })}
                    </span>
                  )}
                </div>
                {target.args.length > 0 && (
                  <p className="text-[10px] text-text-secondary mt-1 font-mono truncate" title={target.args.join(' ')}>
                    {target.args.join(' ')}
                  </p>
                )}
                <div className="flex items-center gap-2 mt-1.5">
                  {running ? (
                    <button className="btn-chip text-[10px] px-2 py-0.5" onClick={() => void stop(running)}>
                      {t('launch.stop')}
                    </button>
                  ) : (
                    <button
                      className="btn-chip text-[10px] px-2 py-0.5"
                      disabled={busy}
                      onClick={() => void run(target)}
                    >
                      {t('launch.run')}
                    </button>
                  )}
                  <button
                    className="text-[10px] text-text-secondary hover:text-primary"
                    onClick={() => setLogOf(running ? running.id : lastRunOf(state, target.id))}
                    disabled={!running && lastRunOf(state, target.id) === 0}
                  >
                    {t('launch.log')}
                  </button>
                  <button
                    className="text-[10px] text-text-secondary hover:text-red-600 dark:hover:text-red-400 ml-auto"
                    disabled={busy || !!running}
                    onClick={() => void remove(target)}
                  >
                    {t('launch.remove')}
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
      )}

      {pending ? (
        <div className="rounded-lg border border-black/5 dark:border-white/10 p-2 space-y-1.5">
          <p className="text-[11px] truncate" title={pending.path}>
            {pending.name}
          </p>
          <p className="text-[10px] text-text-secondary break-all">{pending.path}</p>
          <textarea
            className="input-field text-[10px] w-full font-mono"
            rows={3}
            spellCheck={false}
            value={argText}
            onChange={(e) => setArgText(e.target.value)}
            placeholder={t('launch.argsPlaceholder')}
          />
          <div className="flex gap-2">
            <button className="btn-secondary text-[10px]" disabled={busy} onClick={() => void confirmAdd()}>
              {t('launch.confirmAdd')}
            </button>
            <button
              className="btn-secondary text-[10px]"
              disabled={busy}
              onClick={() => {
                setPending(null);
                setArgText('');
              }}
            >
              {t('common.cancel')}
            </button>
          </div>
        </div>
      ) : (
        <button className="btn-secondary text-xs" disabled={busy} onClick={() => void pick()}>
          {t('launch.add')}
        </button>
      )}

      <p className="text-[10px] text-text-secondary mt-2">{t('launch.contract')}</p>

      {logOf !== null && (
        <div className="mt-2">
          <div className="flex items-center justify-between">
            <span className="text-[10px] text-text-secondary">{t('launch.logTitle', { id: logOf })}</span>
            <button className="text-[10px] text-text-secondary" onClick={() => setLogOf(null)}>
              {t('common.close')}
            </button>
          </div>
          <pre className="mt-1 max-h-40 overflow-auto rounded-lg bg-black/5 dark:bg-white/5 p-2 text-[10px] leading-relaxed whitespace-pre-wrap break-all">
            {logText || t('launch.logEmpty')}
          </pre>
        </div>
      )}
    </div>
  );
}

/** 这个程序最近一次运行的 id（没有就是 0）。 */
function lastRunOf(state: LaunchState, targetId: number): number {
  const row = state.runs.find((r) => r.target_id === targetId);
  return row ? row.id : 0;
}
