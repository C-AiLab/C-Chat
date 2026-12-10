// 卡 J：助手会话右侧面板里的「工具」。
//
// 这一块只有一个立场：工具是用户的勾选，不是插件的权力。所以每一行都写明
// "它是谁家的、它想做什么、现在为什么按不动"，而勾选本身立即落库——没有
// 保存按钮，也就没有"看起来关了其实还开着"的中间状态。
//
// 内置的 `send_message` 也画在这里，但它的勾是只读的：那一条由代发白名单管，
// 面板只负责把人送到设置页，不替用户改名单。

import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { api, type AgentToolInfo } from '../lib/api';
import { useAppStore } from '../stores/appStore';

export default function AssistantToolsPanel() {
  const { t } = useTranslation();
  const openSettings = useAppStore((s) => s.openSettings);
  const settingsOpen = useAppStore((s) => s.settingsOpen);
  const showToast = useAppStore((s) => s.showToast);

  const [tools, setTools] = useState<AgentToolInfo[]>([]);
  const [recipients, setRecipients] = useState<string[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState(false);

  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  // 名单是在设置里改的，而这块面板通常一直开着。所以每次回到它面前都重读一遍：
  // 设置关掉、窗口重新获得焦点，都算"回到它面前"。只读一次的代价是——用户勾完
  // 人回来，这里还写着「当前 0 人」，看起来像代发坏了。
  const reload = useCallback(() => {
    Promise.all([api.getAgentTools(), api.getAssistantRecipients()])
      .then(([ts, rs]) => {
        if (!alive.current) return;
        setTools(ts);
        setRecipients(rs);
        setLoaded(true);
      })
      .catch(() => {
        if (alive.current) setLoaded(true);
      });
  }, []);

  useEffect(() => {
    reload();
  }, [reload, settingsOpen]);

  useEffect(() => {
    const onFocus = () => reload();
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [reload]);

  const toggle = async (id: string) => {
    if (busy) return;
    setBusy(true);
    const current = tools.filter((x) => x.checked).map((x) => x.id);
    const next = current.includes(id) ? current.filter((x) => x !== id) : [...current, id];
    try {
      // 后端会清洗（不存在的、不可用的、重复的都丢掉），用它的结果覆盖本地。
      setTools(await api.setAgentTools(next));
    } catch (e) {
      showToast(String(e), 'err');
    } finally {
      setBusy(false);
    }
  };

  /** 三种 blocked 各一句人话。具体是哪一环，跟在后面。 */
  const blockedText = (tool: AgentToolInfo): string => {
    switch (tool.blocked) {
      case 'not-enabled':
        return t('assistantTools.blockedNotEnabled');
      case 'missing-prerequisite':
        return t('assistantTools.blockedMissingPrereq');
      case 'needs-grant':
        return t('assistantTools.blockedNeedsGrant');
      default:
        return '';
    }
  };

  const checked = tools.filter((x) => x.checked).length;
  // 内置这一条的开关是代发白名单：名单非空才算"开着"。勾是按状态画的，但按不动
  // ——所以用 pointer-events-none 而不是 disabled，disabled 会把勾一起涂成灰色，
  // 让人以为"代发坏了"，其实只是不归这里管。
  const sendOn = recipients.length > 0;

  return (
    <div className="flex-1 min-h-0 overflow-y-auto p-3 space-y-3">
      <p className="text-[11px] text-text-secondary">{t('assistantTools.hint')}</p>

      {/* 内置：只有 send_message，勾由代发白名单决定 */}
      <div>
        <h4 className="text-xs font-semibold text-text-secondary uppercase tracking-wide px-2 mb-1">
          {t('assistantTools.builtin')}
        </h4>
        <div className="flex items-start gap-2 rounded-lg px-2 py-1.5">
          <input
            type="checkbox"
            className="accent-primary mt-0.5 pointer-events-none"
            checked={sendOn}
            readOnly
            tabIndex={-1}
            aria-disabled="true"
            aria-label="send_message"
          />
          <div className="min-w-0">
            <div className="text-xs font-mono truncate">send_message</div>
            <div className={`text-[11px] ${sendOn ? 'text-primary' : 'text-amber-600 dark:text-amber-400'}`}>
              {sendOn
                ? t('assistantTools.builtinOn', { count: recipients.length })
                : t('assistantTools.builtinOff')}
            </div>
            <div className="text-[11px] text-text-secondary">
              {t('assistantTools.builtinControlled', { count: recipients.length })}
            </div>
            <button
              className="text-[11px] text-primary hover:underline"
              onClick={() => openSettings()}
            >
              {t('assistantTools.openSettings')}
            </button>
          </div>
        </div>
      </div>

      {/* 插件的工具 */}
      <div>
        <h4 className="text-xs font-semibold text-text-secondary uppercase tracking-wide px-2 mb-1">
          {t('assistantTools.plugins')}
        </h4>
        {loaded && tools.length === 0 && (
          <p className="text-[11px] text-text-secondary px-2">{t('assistantTools.noPlugins')}</p>
        )}
        {checked === 0 && tools.length > 0 && (
          <p className="text-[11px] text-amber-600 dark:text-amber-400 px-2 mb-1">
            {t('assistantTools.empty')}
          </p>
        )}
        <div className="space-y-1">
          {tools.map((tool) => (
            <label
              key={tool.id}
              className={`flex items-start gap-2 rounded-lg px-2 py-1.5 ${
                tool.blocked ? 'opacity-70' : 'hover:bg-surface-hover cursor-pointer'
              }`}
            >
              <input
                type="checkbox"
                className="accent-primary mt-0.5"
                checked={tool.checked}
                disabled={!!tool.blocked || busy}
                onChange={() => void toggle(tool.id)}
              />
              <span className="min-w-0 flex-1">
                <span className="text-xs block truncate">
                  {tool.package_name} · {tool.name}
                </span>
                <span className="text-[11px] text-text-secondary block truncate">
                  {tool.description}
                </span>
                {tool.blocked && (
                  <span className="text-[11px] text-amber-600 dark:text-amber-400 block">
                    {blockedText(tool)}
                    {tool.reason ? ` · ${tool.reason}` : ''}
                  </span>
                )}
              </span>
            </label>
          ))}
        </div>
      </div>
    </div>
  );
}
