// 定时任务的「待处理」弹窗（卡 B）。
//
// 只在错过不止一班时出现：那种情况下后端故意不自动补——它不知道该按哪天的
// 口径补，补一次是猜，补五次是灌水。所以把决定权交回给人，并给一个
// 「全部跳过」，否则欠三个任务就得点三次。
//
// 关掉窗口不等于处理完：`state='pending'` 存在库里，下次启动还会弹。

import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useAppStore } from '../stores/appStore';

export default function AssistantTasksDialog() {
  const { t } = useTranslation();
  const tasks = useAppStore((s) => s.assistantTasks);
  const act = useAppStore((s) => s.assistantTaskAction);
  const skipAll = useAppStore((s) => s.assistantSkipAllTasks);
  const [dismissed, setDismissed] = useState(false);

  const pending = tasks.filter((task) => task.state === 'pending');
  if (dismissed || pending.length === 0) return null;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/40">
      <div className="panel w-[30rem] max-w-[92vw] rounded-2xl p-5 shadow-xl">
        <h2 className="text-base font-semibold">{t('assistant.tasksTitle')}</h2>
        <p className="mt-1 text-[11px] text-text-secondary">{t('assistant.tasksHint')}</p>

        <div className="mt-3 space-y-2 max-h-72 overflow-y-auto">
          {pending.map((task) => (
            <div key={task.task_id} className="rounded-xl border border-surface-alt p-3">
              <div className="text-sm font-medium truncate">
                {task.title || task.prompt}
              </div>
              <div className="mt-0.5 text-[11px] text-text-secondary">
                {t('assistant.missedRuns', { count: task.missed })} · {task.schedule}
              </div>
              <div className="mt-2 flex gap-2">
                <button
                  className="btn-secondary text-xs !px-2.5 !py-1"
                  onClick={() => act(task.task_id, 'run')}
                >
                  {t('assistant.runNow')}
                </button>
                <button
                  className="btn-secondary text-xs !px-2.5 !py-1"
                  onClick={() => act(task.task_id, 'skip')}
                >
                  {t('assistant.skipOne')}
                </button>
              </div>
            </div>
          ))}
        </div>

        <div className="mt-4 flex items-center justify-between">
          <button className="text-xs text-red-500 hover:underline" onClick={() => skipAll()}>
            {t('assistant.skipAll')}
          </button>
          <button className="btn-secondary text-xs" onClick={() => setDismissed(true)}>
            {t('assistant.later')}
          </button>
        </div>
      </div>
    </div>
  );
}
