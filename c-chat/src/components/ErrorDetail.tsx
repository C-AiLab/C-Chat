// Raw technical detail shown beneath a humanized error. The text is rendered
// verbatim — it is the untouched technical message, never translated.

import { useTranslation } from 'react-i18next';

interface Props {
  detail: string;
  /** `toast` sits on the solid toast bar; `inline` sits on page/card surfaces. */
  tone?: 'toast' | 'inline';
  className?: string;
}

export default function ErrorDetail({ detail, tone = 'inline', className = '' }: Props) {
  const { t } = useTranslation();
  if (!detail) return null;

  if (tone === 'toast') {
    return (
      <div
        className={`mt-2 border-t border-white/25 pt-1.5 cursor-text select-text ${className}`}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="text-[10px] uppercase tracking-wider text-white/70">
          {t('common.errorDetail')}
        </div>
        <pre className="mt-0.5 font-mono text-[11px] leading-snug text-white/95 whitespace-pre-wrap break-all max-h-32 overflow-auto">
          {detail}
        </pre>
      </div>
    );
  }

  return (
    <div className={`mt-2 w-full text-left ${className}`}>
      <div className="text-[10px] uppercase tracking-wider text-text-secondary">
        {t('common.errorDetail')}
      </div>
      <pre className="mt-0.5 rounded-lg bg-black/5 dark:bg-white/10 px-2.5 py-1.5 font-mono text-[11px] leading-snug text-text-secondary whitespace-pre-wrap break-all max-h-28 overflow-auto select-text">
        {detail}
      </pre>
    </div>
  );
}
