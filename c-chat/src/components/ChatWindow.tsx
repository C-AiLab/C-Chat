// Chat window: message list, input bar, file attachment, member panel
//
// Files are NOT auto-accepted on the receiving side: an incoming file shows as
// a pending bubble that the user must right-click -> Download to save (after a
// security warning). Right-click also offers Save As / Decline; double-clicking
// an already-saved file opens it / reveals it in the file manager.

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { open, save, confirm } from '@tauri-apps/plugin-dialog';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { openPath, revealItemInDir } from '@tauri-apps/plugin-opener';
import { copyFile } from '@tauri-apps/plugin-fs';
import { api, type MemberRow, type MessageRow, type SlashCommand, type ExtensionInfo, type ExtensionViewInfo } from '../lib/api';
import { useAppStore, type FailedSend } from '../stores/appStore';
import Avatar from './Avatar';
import ImageLightbox from './ImageLightbox';
import TelemetryPanel from './TelemetryPanel';
import PluginMessageBody from './DirectiveRenderer';
import ExtensionFrame from './ExtensionFrame';
import SuggestPopover, { type SuggestItem } from './SuggestPopover';
import ForwardPicker from './ForwardPicker';
import AssistantToolsPanel from './AssistantToolsPanel';

interface CtxMenu {
  x: number;
  y: number;
  msg: MessageRow;
}

/** Render item: a day divider, a single message, a run of consecutive folded
 *  ones, or a UI-local failed send. */
type ListItem =
  | { kind: 'msg'; m: MessageRow }
  | { kind: 'fold'; key: string; msgs: MessageRow[] }
  | { kind: 'day'; key: string; label: string }
  | { kind: 'fail'; key: string; fail: FailedSend };

/** Recall window: a message may only be recalled within 2 minutes after it
 *  was sent. The backend enforces the same window (never trusts the UI). */
const RECALL_WINDOW_MS = 2 * 60 * 1000;

/**
 * Minimal fold placeholder bar: two thin light-gray lines flanking one line
 * of centered small text — no borders, no background. Clicking expands the
 * run in place (the bar then reads “收起” and collapses it again). Folding is
 * pure UI hiding: rows always stay in the database.
 */
function FoldBar({
  count,
  expanded,
  onToggle,
  t,
}: {
  count: number;
  expanded: boolean;
  onToggle: () => void;
  t: (k: string, o?: Record<string, unknown>) => string;
}) {
  return (
    <button
      className="my-2 flex w-full items-center gap-3 px-2 text-text-secondary/60
                 transition-colors hover:text-text-secondary"
      onClick={onToggle}
      aria-expanded={expanded}
    >
      <span className="h-px flex-1 bg-current opacity-40" aria-hidden />
      <span className="whitespace-nowrap text-xs">
        {expanded ? t('chat.collapseFolded') : t('chat.foldedCount', { count })}
      </span>
      <span className="h-px flex-1 bg-current opacity-40" aria-hidden />
    </button>
  );
}

// Hover meta shows day context too: "14:32" today, "昨天 14:32",
// "11/8 14:32" this year, full date for older messages.
function formatTime(ts: string, t: (k: string) => string): string {
  const d = new Date(ts);
  if (isNaN(d.getTime())) return '';
  const hm = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  const now = new Date();
  const dayStart = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const days = Math.round((dayStart(now) - dayStart(d)) / 86400000);
  if (days === 0) return hm;
  if (days === 1) return `${t('chat.yesterday')} ${hm}`;
  if (d.getFullYear() === now.getFullYear())
    return `${d.toLocaleDateString([], { month: 'numeric', day: 'numeric' })} ${hm}`;
  return `${d.toLocaleDateString([], { year: 'numeric', month: 'numeric', day: 'numeric' })} ${hm}`;
}

function formatSize(bytes?: number): string {
  if (!bytes) return '';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

/** Calendar-day key of a timestamp. Corrupt stamps (NaN dates) fall back to
 *  the raw string so they never merge into a wrong day group. */
function dayKey(ts: string): string {
  const d = new Date(ts);
  return isNaN(d.getTime()) ? ts : d.toDateString();
}

/** Date-divider label: 今天 / 昨天, otherwise the locale short date —
 *  "11月8日" (zh-CN) / "November 8" (en-US); the year is included when the
 *  message predates the current one. */
function dayLabel(ts: string, t: (k: string) => string, lang: string): string {
  const d = new Date(ts);
  if (isNaN(d.getTime())) return '';
  const now = new Date();
  const dayStart = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const days = Math.round((dayStart(now) - dayStart(d)) / 86400000);
  if (days === 0) return t('chat.today');
  if (days === 1) return t('chat.yesterday');
  const locale = lang.startsWith('zh') ? 'zh-CN' : 'en-US';
  return d.toLocaleDateString(
    locale,
    d.getFullYear() === now.getFullYear()
      ? { month: 'long', day: 'numeric' }
      : { year: 'numeric', month: 'long', day: 'numeric' },
  );
}

/** @-token pattern for bubble highlighting (nickname-ish characters). */
const MENTION_RE = /@[\p{L}\p{N}_-]{1,32}/gu;

/** Split a text message into plain/mention spans. @-tokens render in the
 *  theme colour on received bubbles (text-primary); on own bubbles the
 *  bubble itself is already primary-coloured, so mentions turn bold +
 *  underlined instead. Untrusted content stays a text node either way. */
function renderMentionText(text: string, own: boolean): ReactNode[] {
  const out: ReactNode[] = [];
  let last = 0;
  for (const m of text.matchAll(MENTION_RE)) {
    const i = m.index ?? 0;
    if (i > last) out.push(text.slice(last, i));
    out.push(
      <span
        key={i}
        className={
          own
            ? 'font-semibold underline decoration-white/50 underline-offset-2'
            : 'font-semibold text-primary'
        }
      >
        {m[0]}
      </span>,
    );
    last = i + m[0].length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

/** Find the index of an open (unclosed) `@` token ending at `cursor`;
 *  -1 when none. An `@` glued to a preceding word char (a@b.com) is not
 *  a mention; whitespace closes the token. */
function findOpenMention(v: string, cursor: number): number {
  for (let i = cursor - 1; i >= 0; i--) {
    const c = v[i];
    if (c === '@') return i > 0 && /[\p{L}\p{N}@._-]/u.test(v[i - 1]) ? -1 : i;
    if (/\s/u.test(c)) return -1;
  }
  return -1;
}

/**
 * Minimal centered date divider: a small pill naming the calendar day
 * (今天 / 昨天 / 11月8日). Inserted above the first message of each day.
 */
function DayDivider({ label }: { label: string }) {
  return (
    <div className="my-3 flex justify-center select-none">
      <span className="rounded-full bg-surface-alt px-3 py-0.5 text-[11px] text-text-secondary">
        {label}
      </span>
    </div>
  );
}

/**
 * A send the backend REFUSED outright (not a friend anymore, group disbanded,
 * …): the message never entered the delivery pipeline, so it exists only in
 * the UI — a desaturated own-side bubble with an always-visible red ❗.
 * Clicking the ❗ (or the bubble) retries it as a fresh send; success drops
 * the row while the real message arrives via the new-message event.
 */
function FailedSendRow({
  fail,
  t,
  onRetry,
}: {
  fail: FailedSend;
  t: (k: string) => string;
  onRetry: () => void;
}) {
  return (
    <div className="flex justify-end mb-3">
      <div className="flex max-w-[70%] flex-col items-end gap-1">
        <div className="flex items-center gap-1.5">
          <button
            className="grid h-5 w-5 shrink-0 place-items-center rounded-full bg-red-500 text-[12px]
                       font-bold leading-none text-white shadow transition-transform hover:scale-110"
            title={t('chat.sendFailed')}
            aria-label={t('chat.sendFailed')}
            onClick={(e) => {
              e.stopPropagation();
              onRetry();
            }}
          >
            !
          </button>
          <div
            className="bubble cursor-pointer rounded-2xl rounded-br-md bg-primary/55 px-3.5 py-2.5
                       text-sm leading-relaxed break-words shadow-sm transition-colors hover:bg-primary/65"
            title={t('chat.sendFailed')}
            onClick={(e) => {
              e.stopPropagation();
              onRetry();
            }}
          >
            <span className="whitespace-pre-wrap">{renderMentionText(fail.content, true)}</span>
          </div>
        </div>
        <span className="select-none pr-1 text-[11px] text-red-500/80">{t('chat.sendFailed')}</span>
      </div>
    </div>
  );
}

function statusBadge(status?: string | null, own?: boolean, transferId?: string, fileName?: string) {
  // Files show a status badge; plain messages (no transfer_id) show nothing.
  if (!transferId) return null;
  if (own) {
    if (status === 'waiting') return 'badgeWaitingPeer';
    if (status === 'pending' || status === 'accepted' || status === 'active') return 'badgeSending';
    if (status === 'cancelled') return 'badgeCancelled';
    if (status === 'failed' || status === 'timeout' || status === 'declined') {
      return 'badgeFailed';
    }
    return 'badgeSaved';
  }
  if (status === 'pending') return 'badgeWaiting';
  if (status === 'accepted' || status === 'waiting' || status === 'active') return null;
  if (status === 'declined') return 'badgeDeclined';
  if (status === 'cancelled') return 'badgeCancelled';
  if (status === 'failed' || status === 'timeout') return 'badgeFailed';
  if (fileName) return 'badgeSaved';
  return 'badgeWaiting';
}

/** Line icons for the meta row under a bubble. Inline SVG in `currentColor`
 *  so they sit in the same gray as the timestamp instead of shipping a font. */
function IconCopy() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round">
      <rect x="5.2" y="5.2" width="8" height="8" rx="1.6" />
      <path d="M3 10.2V3.9a1 1 0 0 1 1-1h6.3" />
    </svg>
  );
}

function IconForward() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round">
      <path d="M9.4 3.6 13.6 7.1l-4.2 3.5" />
      <path d="M13.4 7.1H7.2a4 4 0 0 0-4 4v1.3" />
    </svg>
  );
}

function IconInfo() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round">
      <circle cx="8" cy="8" r="6" />
      <path d="M8 7.4v4" />
      <path d="M8 4.9h.01" />
    </svg>
  );
}

function MessageBubble({
  msg,
  own,
  receiptCount,
  t,
  onContextMenu,
  onOpenFile,
    onOpenImage,
    onCopyText,
    onForward,
    devMode,
    onOpenTelemetry,
    onRetryMessage,
    onRetryFile,
    onCancelFile,
    onReply,
    onEdit,
    onJumpQuote,
}: {
  msg: MessageRow;
  own: boolean;
  receiptCount?: number;
  t: (k: string, o?: Record<string, unknown>) => string;
  onContextMenu: (e: React.MouseEvent, m: MessageRow) => void;
  onOpenFile: (m: MessageRow) => void;
    onOpenImage: (m: MessageRow) => void;
    /** Shared copy handler (hover bar + right-click menu use the same one). */
    onCopyText: (m: MessageRow) => void;
    /** Open the forward target picker for this message. */
    onForward: (m: MessageRow) => void;
    devMode: boolean;
    onOpenTelemetry: (m: MessageRow) => void;
    /** Retry a failed text delivery (server-side pending->failed path). */
    onRetryMessage: (m: MessageRow) => void;
    /** Retry a failed outbound file transfer from the bubble. */
    onRetryFile: (m: MessageRow) => void;
    /** Cancel an in-flight outbound file transfer from the bubble. */
    onCancelFile: (m: MessageRow) => void;
    /** Start a quoted reply to this message. */
    onReply: (m: MessageRow) => void;
    /** Start editing this own text message. */
    onEdit: (m: MessageRow) => void;
    /** Scroll to the quoted original (if it is still in the loaded page). */
    onJumpQuote: (refId: string) => void;
}) {
  const badge = statusBadge(msg.file_status, own, msg.transfer_id, msg.file_name);
  const delivery = msg.delivery_state || (msg.is_sent ? 'sent' : 'pending');
  const fileInFlight =
    msg.file_status === 'waiting' ||
    msg.file_status === 'pending' ||
    msg.file_status === 'accepted' ||
    msg.file_status === 'active' ||
    (!msg.file_status && !!msg.transfer_id && !msg.transfer_path);
  const fileFailed =
    msg.file_status === 'failed' ||
    msg.file_status === 'timeout' ||
    msg.file_status === 'declined' ||
    msg.file_status === 'cancelled';
  // A message that is just the link is rendered as a card only; otherwise the
  // surrounding text stays visible above the card(s).

  // Recalled: a compact, gray, non-copyable notice in place of the bubble.
  // The row itself is never deleted (no layout collapse); the content was
  // already cleared by the backend, so there is nothing left to select.
  if (msg.is_recalled) {
    const notice = own
      ? t('chat.recallOwn')
      : msg.chat_type === 'group'
        ? t('chat.recallBy', { name: msg.sender_username || t('common.unknown') })
        : t('chat.recallOther');
    return (
      <div className={`group flex ${own ? 'justify-end' : 'justify-start'} mb-2`}>
        <div className={`flex flex-col gap-1 ${own ? 'items-end' : 'items-start'}`}>
          <span className="select-none text-xs italic text-text-secondary/70">{notice}</span>
          {/* Recalled rows keep the meta row (time only) but never the
              copy/forward/detail icons — there is no content left. */}
          <div className="flex select-none items-center gap-1 self-start pl-1.5 text-[11px] leading-none text-text-secondary/70">
            {formatTime(msg.timestamp, t)}
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className={`group flex ${own ? 'justify-end' : 'justify-start'} mb-3`}>
      <div className={`max-w-[70%] ${own ? 'items-end' : 'items-start'} flex flex-col gap-1`}>
        {!own && (
          <span className="text-xs text-text-secondary ml-1">{msg.sender_username}</span>
        )}
        {/* 卡 H：这条不是你亲手打的。角标只说明"谁起草的"，消息本身仍然是
            你发的——所以它长得像注脚，不像另一个发言者。 */}
        {msg.via ? (
          <span className="select-none self-start rounded border border-border/70 bg-surface px-1 py-0.5 text-[10px] leading-none text-text-secondary">
            {msg.via === 'assistant' ? t('chat.viaAssistant') : t('chat.viaPlugin', { name: String(msg.via).replace(/^ext:/, '').slice(0, 8) })}
          </span>
        ) : null}
        <div
          className={`bubble relative rounded-2xl px-3.5 py-2.5 text-sm leading-relaxed break-words shadow-sm ${
            own
              ? 'bubble-own bg-primary text-white rounded-br-md'
              : 'bubble-other bg-surface border rounded-bl-md'
          }`}
          onContextMenu={(e) => onContextMenu(e, msg)}
        >
          {msg.reply_to && (
            <button
              type="button"
              className={`mb-1.5 flex w-full max-w-full items-center gap-1 rounded-lg px-2 py-1 text-left text-[11px] leading-snug transition-colors ${
                own ? 'bg-white/15 hover:bg-white/25' : 'bg-surface-alt hover:bg-border/40'
              }`}
              title={t('chat.jumpToQuote')}
              onClick={(e) => {
                e.stopPropagation();
                onJumpQuote(msg.reply_to!.msg_id);
              }}
            >
              <span className={`shrink-0 font-medium ${own ? 'text-white/90' : 'text-primary'}`}>
                {msg.reply_to.sender}
              </span>
              <span className={`truncate ${own ? 'text-white/70' : 'text-text-secondary'}`}>
                {msg.reply_to.content}
              </span>
            </button>
          )}
          {msg.content_type.startsWith('plugin:') || msg.content_type === 'card' ? (
            <PluginMessageBody msg={msg} own={own} />
          ) : (
            <>
          {msg.content_type === 'image' && msg.thumbnail && (
            <img
              src={msg.thumbnail}
              alt={msg.file_name ?? 'image'}
              className="rounded-lg max-h-56 mb-1.5 cursor-zoom-in transition-opacity hover:opacity-90"
              onClick={() => onOpenImage(msg)}
            />
          )}
          {(msg.content_type === 'file' || (msg.content_type === 'image' && !msg.thumbnail)) && (
            <div
              className="flex items-center gap-2.5 py-1 cursor-pointer hover:opacity-90"
              onDoubleClick={() => onOpenFile(msg)}
            >
              <div
                className={`w-9 h-9 rounded-lg flex items-center justify-center text-lg ${
                  own ? 'bg-white/20' : 'bg-primary/10'
                }`}
              >
                📄
              </div>
              <div>
                <div className="font-medium text-[13px]">{msg.file_name}</div>
                <div className={`text-xs ${own ? 'text-white/70' : 'text-text-secondary'}`}>
                  {formatSize(msg.file_size)}
                </div>
              </div>
            </div>
          )}
          {msg.content_type === 'text' && (
            <span className="whitespace-pre-wrap">{renderMentionText(msg.content, own)}</span>
          )}
          {msg.content_type === 'image' && msg.thumbnail && (
            <div className={`text-xs mt-1 ${own ? 'text-white/70' : 'text-text-secondary'}`}>
              {msg.file_name}
            </div>
          )}
            </>
          )}
          {badge && (
            <div
              className={`text-[11px] mt-1 font-medium flex items-center gap-2 ${
                own
                  ? badge === 'badgeFailed'
                    ? 'text-red-200'
                    : 'text-white/70'
                  : 'text-amber-500'
              }`}
            >
              <span>{t(`files.${badge}`)}</span>
              {own && fileInFlight && (
                <button
                  className="underline hover:no-underline"
                  onClick={(e) => {
                    e.stopPropagation();
                    onCancelFile(msg);
                  }}
                >
                  {t('files.cancel')}
                </button>
              )}
              {own && fileFailed && (
                <button
                  className={own ? 'text-red-200 underline hover:no-underline' : 'underline'}
                  onClick={(e) => {
                    e.stopPropagation();
                    onRetryFile(msg);
                  }}
                >
                  {t('files.retry')}
                </button>
              )}
            </div>
          )}
        </div>
        {/* Meta row under the bubble: the time stays visible in quiet gray,
            the icon actions (copy / forward / details) appear on hover. The
            row hugs the bubble's left edge and lives outside it, so nothing
            competes with the text and nothing shifts when icons show up. */}
        <div className="flex select-none items-center gap-1 self-start pl-1.5 text-[11px] leading-none text-text-secondary/70">
          <span className="tabular-nums">{formatTime(msg.timestamp, t)}</span>
          {msg.is_edited && (
            <span className="italic opacity-70" title={msg.edited_at ?? undefined}>
              {t('chat.edited')}
            </span>
          )}
          {own && delivery === 'failed' && (
            <button
              className="text-red-500 font-bold leading-none px-0.5 hover:text-red-600"
              title={t('files.retry')}
              onClick={(e) => {
                e.stopPropagation();
                if (msg.transfer_id) onRetryFile(msg);
                else onRetryMessage(msg);
              }}
            >
              !
            </button>
          )}
          {own && delivery !== 'failed' && (
            <span className={delivery === 'sent' ? '' : 'opacity-60'}>
              {delivery === 'sent' ? '✓' : '⏳'}
            </span>
          )}
          {own && receiptCount !== undefined && receiptCount > 0 && (
            <span className="text-primary">✓✓ {receiptCount}</span>
          )}
          {/* Trailing actions: quiet gray line icons, revealed on hover.
              Copy and forward only exist for text rows (there is no text
              payload to copy elsewhere); details is dev-mode only. */}
<span className="ml-0.5 flex items-center gap-0.5 opacity-0 transition-opacity duration-150 group-hover:opacity-100">
            <button
              className="rounded-md p-1 transition-colors hover:bg-surface-alt hover:text-text-secondary"
              title={t('chat.replyAction')}
              onClick={(e) => {
                e.stopPropagation();
                onReply(msg);
              }}
            >
              <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round">
                <path d="M6.6 4.1 2.4 7.6l4.2 3.5" />
                <path d="M2.6 7.6h5.8a4 4 0 0 1 4 4v1.2" />
              </svg>
            </button>
            {own && msg.content_type === 'text' && (
              <button
                className="rounded-md p-1 transition-colors hover:bg-surface-alt hover:text-text-secondary"
                title={t('chat.editAction')}
                onClick={(e) => {
                  e.stopPropagation();
                  onEdit(msg);
                }}
              >
                <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M10.9 2.9 13.1 5.1 5.6 12.6 2.7 13.3l.7-2.9z" />
                </svg>
              </button>
            )}
            {msg.content_type === 'text' && (
              <button
                className="rounded-md p-1 transition-colors hover:bg-surface-alt hover:text-text-secondary"
                title={t('common.copy')}
                onClick={(e) => {
                  e.stopPropagation();
                  onCopyText(msg);
                }}
              >
                <IconCopy />
              </button>
            )}
            {msg.content_type === 'text' && (
              <button
                className="rounded-md p-1 transition-colors hover:bg-surface-alt hover:text-text-secondary"
                title={t('chat.forwardAction')}
                onClick={(e) => {
                  e.stopPropagation();
                  onForward(msg);
                }}
              >
                <IconForward />
              </button>
            )}
            {devMode && (
              <button
                className="rounded-md p-1 transition-colors hover:bg-surface-alt hover:text-text-secondary"
                title={t('telemetry.open')}
                onClick={(e) => {
                  e.stopPropagation();
                  onOpenTelemetry(msg);
                }}
              >
                <IconInfo />
              </button>
            )}
          </span>
        </div>
      </div>
    </div>
  );
}

export default function ChatWindow() {
  const { t, i18n } = useTranslation();
  const activeChat = useAppStore((s) => s.activeChat);
  const messages = useAppStore((s) => s.messages);
  const friends = useAppStore((s) => s.friends);
  const groups = useAppStore((s) => s.groups);
  const receipts = useAppStore((s) => s.receipts);
  const profile = useAppStore((s) => s.profile);
  const transfers = useAppStore((s) => s.transfers);
  const rosterTick = useAppStore((s) => s.rosterTick);
  const showToast = useAppStore((s) => s.showToast);
  const historyLoading = useAppStore((s) => s.historyLoading);
  const historyExhausted = useAppStore((s) => s.historyExhausted);
  const loadOlder = useAppStore((s) => s.loadOlder);
  const loadMessages = useAppStore((s) => s.loadMessages);
  const devMode = useAppStore((s) => s.devMode);
  const toggleMuteChat = useAppStore((s) => s.toggleMuteChat);
  const chatMuted = useAppStore((s) => !!s.activeChat && s.mutedChats.includes(s.activeChat.id));
  const failedSends = useAppStore((s) => s.failedSends);
  const addFailedSend = useAppStore((s) => s.addFailedSend);
  const removeFailedSend = useAppStore((s) => s.removeFailedSend);
  const setStoreDraft = useAppStore((s) => s.setDraft);
  const unreadDivider = useAppStore((s) => s.unreadDivider);

  // Canvas container (card 5b): enabled extensions that declare a `canvas`
  // view get an entry in the chat header, drawn as a right-side panel. The
  // panel is host chrome; the extension only fills the inside. No entry exists
  // when no such view exists, so an extension-free install looks unchanged.
  const [canvasViews, setCanvasViews] = useState<{ ext: ExtensionInfo; view: ExtensionViewInfo }[]>([]);
  const [canvasOpen, setCanvasOpen] = useState(false);
  /** Which canvas to draw when a package ships more than one. */
  const [canvasPick, setCanvasPick] = useState('');
  // Card 19: the rooms an enabled package declared, shown in the header. A
  // room is the one thing this app does that neither VS Code nor Chrome can:
  // it reaches another person. Leaving it buried in settings made the most
  // exclusive thing in the product invisible, so the reachable ones are drawn
  // right here, next to the conversation they belong to.
  /** 卡 F 修正：这个进程会不会关窗后继续活着。视图要能自己说明"定时任务
   *  现在不会跑"，所以这个事实必须传进 frame，而不是让插件去猜。 */
  const [closeToTray, setCloseToTray] = useState(false);
  /** 卡 G：包往会话头部放的入口。入口只在自己那扇门开着时出现。 */
  const [headerContribs, setHeaderContribs] = useState<
    { ext: ExtensionInfo; title: string; view: ExtensionViewInfo }[]
  >([]);
  const [roomChips, setRoomChips] = useState<
    { ext: ExtensionInfo; room: { id: string; title: string; seats: number }; view?: ExtensionViewInfo }[]
  >([]);
  useEffect(() => {
    let alive = true;
    api
      .listExtensions()
      .then((list) => {
        if (!alive) return;
        const enabled = list.filter((e) => e.state === 'enabled');
        // Card 33: a canvas is a door of its own (`ui:canvas`). Refused means the
        // chat header shows no chip — not a chip that opens a blank panel.
        const canvased = enabled.filter((e) => (e.services ?? []).includes('canvas'));
        setCanvasViews(
          canvased.flatMap((e) =>
            e.views.filter((v) => v.container === 'canvas').map((v) => ({ ext: e, view: v })),
          ),
        );
        setHeaderContribs(
          enabled.flatMap((e) =>
            (e.contributions ?? [])
              .filter((c) => c.slot === 'chat.header' && c.reachable)
              .flatMap((c) => {
                const view = e.views.find((v) => v.id === c.view);
                return view ? [{ ext: e, title: c.title || view.title, view }] : [];
              }),
          ),
        );
        setRoomChips(
          canvased.flatMap((e) =>
            (e.rooms ?? [])
              .filter((r) => r.reachable)
              .map((r) => ({
                ext: e,
                room: { id: r.id, title: r.title, seats: r.seats },
                view: e.views.find((v) => v.container === 'canvas'),
              })),
          ),
        );
      })
      .catch(() => {
        /* a broken registry must not break the chat window */
      });
    return () => {
      alive = false;
    };
  }, []);

  // 面板能画的东西：画布视图 + 贡献点指向的视图。后者可能是个 sidebar 视图，
  // 但在这个抽屉里它同样是"一页"，何必为容器再分一套开关。
  useEffect(() => {
    let alive = true;
    const read = () =>
      api
        .getSetting('close_to_tray')
        .then((v) => {
          if (alive) setCloseToTray(v === '1' || v === 'true');
        })
        .catch(() => {});
    void read();
    // 设置页关掉之后窗口重新拿到焦点，此时重读一次：没有事件总线，焦点是最
    // 便宜的"刚刚可能改过"信号。
    const onFocus = () => void read();
    window.addEventListener('focus', onFocus);
    return () => {
      alive = false;
      window.removeEventListener('focus', onFocus);
    };
  }, []);

  const panelViews = [
    ...canvasViews,
    ...headerContribs.map((h) => ({ ext: h.ext, view: h.view })),
  ];
  const canvasShown =
    panelViews.find((i) => `${i.ext.id}:${i.view.id}` === canvasPick) ?? panelViews[0];

  const sendErrorText = (e: unknown) => {    const msg = String(e);
    if (msg === 'not_friend') return t('friends.notFriend');
    if (msg === 'peer_unreachable') return t('common.peerUnreachable');
    if (msg === 'privacy_rejected') return t('common.peerPrivacyRejected');
    return msg;
  };

  const [draft, setDraftRaw] = useState('');
  const draftChatRef = useRef<string | null>(null);
  const changeDraft = (v: string) => {
    setDraftRaw(v);
    if (draftChatRef.current) setStoreDraft(draftChatRef.current, v);
  };
  const [replyTo, setReplyTo] = useState<MessageRow | null>(null);
  const [editing, setEditing] = useState<MessageRow | null>(null);
  const [dragOver, setDragOver] = useState(false);
  const [sending, setSending] = useState(false);
  const [members, setMembers] = useState<MemberRow[]>([]);
  const [showMembers, setShowMembers] = useState(false);
  const [ctx, setCtx] = useState<CtxMenu | null>(null);
  // Context menu node — measured right after mount so the clamp effect below
  // can keep it inside the viewport (its width/height are unknown at open
  // time: the item count decides the height, the widest label the width).
  const ctxMenuRef = useRef<HTMLDivElement>(null);

  // Clamp the menu into the viewport after layout, before paint: without
  // this, a bubble right-clicked at the very bottom/right edge of the window
  // opens half-clipped off-screen (the last messages sit right above the
  // composer, so this happens on any right-click near the bottom).
  // Runs synchronously before the browser paints, so there is no flicker;
  // re-runs whenever a new menu opens (the `ctx` object is fresh each time).
  // NOTE: must live above the `if (!activeChat) return` early exit — hooks
  // must run on every render unconditionally (React error #310 otherwise).
  useLayoutEffect(() => {
    const el = ctxMenuRef.current;
    if (!el || !ctx) return;
    // A fixed shrink-to-fit box near the right edge collapses to min-width
    // (the available space clamps it), which would under-measure the natural
    // width. Park it at (0,0) first so it lays out at full size, then clamp.
    el.style.left = '0px';
    el.style.top = '0px';
    const { width, height } = el.getBoundingClientRect();
    const maxX = window.innerWidth - width - 8;
    const maxY = window.innerHeight - height - 8;
    el.style.left = `${Math.max(8, Math.min(ctx.x, maxX))}px`;
    el.style.top = `${Math.max(8, Math.min(ctx.y, maxY))}px`;
  }, [ctx]);
  const bottomRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const [lightbox, setLightbox] = useState<MessageRow | null>(null);
  // Dev telemetry sidebar target (dev mode only entry point).
  const [telemetryMsg, setTelemetryMsg] = useState<MessageRow | null>(null);
  // Message being forwarded; non-null opens the target picker.
  const [forwarding, setForwarding] = useState<MessageRow | null>(null);

  // Drafts are per conversation: switching chats swaps the composer text and
  // drops any half-finished reply/edit context from the previous chat.
  useEffect(() => {
    const id = activeChat?.id ?? null;
    draftChatRef.current = id;
    setDraftRaw(id ? useAppStore.getState().drafts[id] ?? '' : '');
    setReplyTo(null);
    setEditing(null);
    setMentionOpen(false);
    setSlashOpen(false);
  }, [activeChat?.id]);

  // --- Composer: @-mentions + /-commands ---------------------------------
  //
  // Two independent composer features sharing ONE popover component:
  //  - `@` mid-text opens the member list (filter as you type);
  //  - a LEADING `/` opens the command list and takes over the composer:
  //    `@` is then just an argument, never mention-parsed, and send()
  //    NEVER sends the text as a normal message — it routes to the
  //    backend `execute_command` dispatcher instead.
  const taRef = useRef<HTMLTextAreaElement>(null);
  const [mentionOpen, setMentionOpen] = useState(false);
  const [mentionQuery, setMentionQuery] = useState('');
  const [mentionIdx, setMentionIdx] = useState(0);
  /** Index of the still-open `@` in the draft (-1 = none). */
  const mentionAtRef = useRef(-1);
  const [slashOpen, setSlashOpen] = useState(false);
  const [slashIdx, setSlashIdx] = useState(0);
  /** Command registry: native (Rust core) + enabled plugin commands. */
  const [commands, setCommands] = useState<SlashCommand[]>([]);
  /** Confirmed @-picks for this draft: display name → peer id | "all". */
  const pickedMentionsRef = useRef<Map<string, string>>(new Map());

  // Multi-select (message folding) mode + locally expanded folded runs.
  const [selectMode, setSelectMode] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<number>>(new Set());
  const [expandedRuns, setExpandedRuns] = useState<Set<string>>(new Set());
  const markFolded = useAppStore((s) => s.markFolded);

  const list = useMemo(
    () => (activeChat ? messages[activeChat.id] ?? [] : []),
    [activeChat, messages],
  );

  /** UI-local failed sends for the open chat (backend refused them — they
   *  never entered the DB, so they merge into the timeline here only). */
  const failedList = useMemo(
    () => (activeChat ? failedSends[activeChat.id] ?? [] : []),
    [activeChat, failedSends],
  );

  /** DB messages + failed sends in one chronological stream. */
  const merged = useMemo<Array<MessageRow | FailedSend>>(() => {
    if (!failedList.length) return list;
    return [...list, ...failedList].sort(
      (a, b) => new Date(a.timestamp).getTime() - new Date(b.timestamp).getTime(),
    );
  }, [list, failedList]);

  // Group the stream into render items: a day divider before the first
  // message of each calendar day, consecutive folded messages into runs
  // (each renders as one placeholder bar unless locally expanded), and each
  // failed send as its own red-❗ row. Chronological order is untouched.
  const items = useMemo<ListItem[]>(() => {
    const out: ListItem[] = [];
    let run: MessageRow[] = [];
    let curDay = '';
    const flush = () => {
      if (run.length) {
        out.push({ kind: 'fold', key: `f${run[0].id}`, msgs: run });
        run = [];
      }
    };
    for (const it of merged) {
      const day = dayKey(it.timestamp);
      if (day !== curDay) {
        flush();
        curDay = day;
        const label = dayLabel(it.timestamp, t, i18n.language);
        if (label) out.push({ kind: 'day', key: `d${day}`, label });
      }
      if ('localId' in it) {
        flush();
        out.push({ kind: 'fail', key: `x${it.localId}`, fail: it });
      } else if (it.is_folded) {
        run.push(it);
      } else {
        flush();
        out.push({ kind: 'msg', m: it });
      }
    }
    flush();
    return out;
  }, [merged, t, i18n.language]);

  /** First message id at/after the unread anchor (divider sits above it). */
  const dividerId = useMemo(() => {
    if (!activeChat || !unreadDivider || unreadDivider.chatId !== activeChat.id) return null;
    const hit = list.find((m) => m.id >= unreadDivider.fromId);
    return hit?.id ?? null;
  }, [activeChat, unreadDivider, list]);

  const friend = useMemo(
    () =>
      activeChat?.type === 'direct'
        ? friends.find((f) => f.peer_id === activeChat.id)
        : undefined,
    [activeChat, friends],
  );

  const group = useMemo(
    () =>
      activeChat?.type === 'group'
        ? groups.find((g) => g.topic === activeChat.id)
        : undefined,
    [activeChat, groups],
  );

  /** 卡 J：助手会话的右侧面板画工具表，而不是画布。 */
  const isAssistantChat = activeChat?.type === 'direct' && friend?.kind === 'assistant';

  // 助手会话：先问后端"配好了没有"（地址、模型名、key 三样齐全才算 ready）。
  // 没配好时不让消息发出去换回一句"收到：xxx"，而是停下来引导用户去设置；
  // 从设置页回来（settingsOpen 变化）会重新读一次，配好立刻恢复聊天。
  const openSettings = useAppStore((s) => s.openSettings);
  const settingsOpen = useAppStore((s) => s.settingsOpen);
  const [assistantReady, setAssistantReady] = useState<boolean | null>(null);
  const [guideHit, setGuideHit] = useState(0);
  const [guideFlash, setGuideFlash] = useState(false);
  useEffect(() => {
    if (!isAssistantChat) {
      setAssistantReady(null);
      return;
    }
    let cancelled = false;
    api
      .getAssistantConfig()
      .then((cfg) => {
        if (cancelled) return;
        const fallback = !!(cfg.base_url.trim() && cfg.model.trim() && cfg.has_key);
        setAssistantReady(typeof cfg.ready === 'boolean' ? cfg.ready : fallback);
      })
      .catch(() => {
        // 读不到配置时别把用户拦在门外：放行，让后端兜底回话。
        if (!cancelled) setAssistantReady(true);
      });
    return () => {
      cancelled = true;
    };
  }, [isAssistantChat, activeChat?.id, settingsOpen]);
  useEffect(() => {
    if (!guideHit) return;
    setGuideFlash(true);
    const id = window.setTimeout(() => setGuideFlash(false), 1200);
    return () => window.clearTimeout(id);
  }, [guideHit]);
  const assistantNeedsSetup = isAssistantChat && assistantReady === false;

  // --- Composer: data sources + interaction ------------------------------

  // Command registry (native + enabled plugin commands), refreshed per chat.
  useEffect(() => {
    if (!activeChat) return;
    api.listCommands().then(setCommands).catch(() => setCommands([]));
  }, [activeChat?.id]);

  /** Short peer id hint for the member list. */
  const shortId = (id: string) => (id.length > 14 ? `${id.slice(0, 8)}…${id.slice(-4)}` : id);

  /** @-mention candidates: group members (plus @所有人) or the direct peer. */
  const mentionSource = useMemo<SuggestItem[]>(() => {
    const out: SuggestItem[] = [];
    if (activeChat?.type === 'group') {
      for (const m of members) {
        if (m.peer_id === profile?.peer_id) continue; // self needs no mention
        out.push({
          key: m.peer_id,
          lead: <Avatar name={m.username} size={20} />,
          label: m.username || t('common.unknown'),
          hint: shortId(m.peer_id),
        });
      }
      out.push({
        key: 'all',
        lead: '👥',
        label: t('chat.mentionAll'),
        hint: t('chat.mentionAllHint'),
      });
    } else if (friend) {
      out.push({
        key: friend.peer_id,
        lead: (
          <Avatar
            type={friend.avatar_type}
            data={friend.avatar_data}
            name={friend.username}
            size={20}
          />
        ),
        label: friend.username || t('common.unknown'),
        hint: shortId(friend.peer_id),
      });
    }
    return out;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeChat, members, friend, profile, t]);

  /** Filtered member list for the open @-token. */
  const mentionItems = useMemo(() => {
    if (!mentionOpen) return [];
    const q = mentionQuery.toLowerCase();
    return mentionSource.filter((it) => !q || it.label.toLowerCase().includes(q));
  }, [mentionOpen, mentionQuery, mentionSource]);

  /** Command list for the open /-token (native ⚡ vs plugin 🧩/icon). */
  const slashItems = useMemo<SuggestItem[]>(() => {
    if (!slashOpen) return [];
    const spaceAt = draft.indexOf(' ');
    const token = (spaceAt === -1 ? draft : draft.slice(0, spaceAt)).slice(1).toLowerCase();
    const desc = (c: SlashCommand) =>
      c.description?.[i18n.language.startsWith('en') ? 'en-US' : 'zh-CN'] ??
      c.description?.['zh-CN'] ??
      c.description?.['en-US'] ??
      '';
    return commands
      .filter((c) => c.name.startsWith(token))
      .map((c) => ({
        key: `${c.kind}:${c.name}`,
        // Only native commands exist since the plugin-subsystem excision.
        lead: '⚡',
        label: `/${c.name}`,
        hint: `${t('command.native')} · ${desc(c)}${c.args_hint ? ` ${c.args_hint}` : ''}`,
      }));
  }, [slashOpen, draft, commands, i18n.language, t]);

  const closeMention = () => {
    setMentionOpen(false);
    setMentionQuery('');
    mentionAtRef.current = -1;
  };

  /** Composer change hook: drives BOTH popovers from the live caret. */
  const onDraftChange = (v: string, cursor: number) => {
    changeDraft(v);
    // A leading '/' takes over the whole composer: command mode. '@' is
    // then just an argument (e.g. /kick @Alice) — never mention-parsed.
    if (v.startsWith('/')) {
      closeMention();
      setSlashOpen(v.indexOf(' ') === -1);
      setSlashIdx(0);
      return;
    }
    setSlashOpen(false);
    const at = findOpenMention(v, cursor);
    if (at !== -1) {
      mentionAtRef.current = at;
      setMentionQuery(v.slice(at + 1, cursor));
      setMentionOpen(true);
      setMentionIdx(0);
    } else {
      closeMention();
    }
  };

  /** Keyboard: the open popover eats ↑/↓ (wrap), Enter/Tab (confirm), Esc. */
  const onComposerKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    const mentionActive = mentionOpen && mentionItems.length > 0;
    const slashActive = slashOpen && slashItems.length > 0;
    if (mentionActive || slashActive) {
      const items = mentionActive ? mentionItems : slashItems;
      const idx = mentionActive ? mentionIdx : slashIdx;
      const setIdx = mentionActive ? setMentionIdx : setSlashIdx;
      const apply = mentionActive ? applyMention : applyCommand;
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        setIdx(idx >= items.length - 1 ? 0 : idx + 1);
        return;
      }
      if (e.key === 'ArrowUp') {
        e.preventDefault();
        setIdx(idx <= 0 ? items.length - 1 : idx - 1);
        return;
      }
      if (e.key === 'Enter' || e.key === 'Tab') {
        e.preventDefault();
        apply(items[Math.min(idx, items.length - 1)]);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closeMention();
        setSlashOpen(false);
        return;
      }
    }
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      send();
    }
  };

  /** Confirm a member pick: replace the open @token with @name + space. */
  const applyMention = (item: SuggestItem) => {
    const at = mentionAtRef.current;
    if (at < 0) return;
    const label = item.key === 'all' ? t('chat.mentionAll') : item.label;
    const tokenLen = 1 + mentionQuery.length; // '@' + typed filter text
    const before = draft.slice(0, at);
    const rest = draft.slice(at + tokenLen);
    const inserted = `@${label} `;
    changeDraft(before + inserted + rest);
    // Remember the pick so send() can resolve it back to a Peer ID.
    pickedMentionsRef.current.set(label, item.key);
    closeMention();
    const caret = (before + inserted).length;
    requestAnimationFrame(() => taRef.current?.setSelectionRange(caret, caret));
  };

  /** Confirm a command pick: complete "/name " (args may follow). */
  const applyCommand = (item: SuggestItem) => {
    changeDraft(`${item.label} `);
    setSlashOpen(false);
    setSlashIdx(0);
    const caret = item.label.length + 1;
    requestAnimationFrame(() => taRef.current?.setSelectionRange(caret, caret));
  };

  // Active transfer progress for this chat (direct or group). Match by the
  // transfer ids referenced by the chat's file messages.
  const activeTransfer = useMemo(() => {
    const chatMessages = activeChat ? messages[activeChat.id] ?? [] : [];
    for (const m of chatMessages) {
      const tr = m.transfer_id ? transfers[m.transfer_id] : undefined;
      if (tr && tr.info.status === 'active') return tr;
    }
    return undefined;
  }, [transfers, messages, activeChat]);

  // Auto-scroll to the newest message — but ONLY when the list grew at the
  // bottom (a live arrival, a failed-send row, or opening a chat). Prepending
  // an older history page must never yank the viewport away from what the
  // user is reading; the scroll anchor restore below compensates instead.
  const lastIdRef = useRef<number | null>(null);
  const lastFailCountRef = useRef(0);
  useEffect(() => {
    const lastId = list.length ? list[list.length - 1].id : null;
    const grewAtBottom =
      (lastId !== null && lastId !== lastIdRef.current) ||
      failedList.length !== lastFailCountRef.current;
    lastIdRef.current = lastId;
    lastFailCountRef.current = failedList.length;
    if (grewAtBottom) {
      const st = useAppStore.getState();
      if (!(st.unreadDivider && st.unreadDivider.chatId === activeChat?.id)) {
        bottomRef.current?.scrollIntoView({ behavior: 'smooth' });
      }
    }
  }, [list.length, failedList.length, activeChat?.id]);

  // Opening a chat with unread messages lands on the red divider line
  // instead of the very bottom, so "what did I miss" starts at the right row.
  useEffect(() => {
    if (!activeChat || !unreadDivider || unreadDivider.chatId !== activeChat.id) return;
    if (dividerId === null) return;
    const tmr = setTimeout(() => {
      scrollRef.current
        ?.querySelector('[data-unread-divider]')
        ?.scrollIntoView({ block: 'start' });
    }, 60);
    return () => clearTimeout(tmr);
  }, [activeChat, unreadDivider, dividerId, list.length]);

  // --- Global-search jump ---------------------------------------------------
  //
  // A pending `jumpTarget` (set by jumpToMessage in the store, which keeps
  // loading history pages until the row exists) scrolls the matching row
  // into view and flashes it. Runs after the auto-scroll effect above so the
  // jump wins when both fire on a fresh chat open.
  const jumpTarget = useAppStore((s) => s.jumpTarget);
  const clearJumpTarget = useAppStore((s) => s.clearJumpTarget);
  useEffect(() => {
    if (!activeChat || !jumpTarget || jumpTarget.chatId !== activeChat.id) return;
    const el = scrollRef.current?.querySelector<HTMLElement>(
      `[data-mid="${jumpTarget.messageId}"]`,
    );
    if (!el) return; // not loaded yet — the store keeps walking history pages
    el.scrollIntoView({ behavior: 'smooth', block: 'center' });
    el.classList.add('search-flash');
    const timer = setTimeout(() => el.classList.remove('search-flash'), 1600);
    clearJumpTarget();
    return () => clearTimeout(timer);
    // `messages` re-runs this as older pages land; the querySelector makes
    // the pass cheap until the row finally appears.
  }, [messages, activeChat, jumpTarget, clearJumpTarget]);

  // --- Upward history pagination -----------------------------------------
  //
  // Reaching the top of the list fetches one more page of history (store's
  // loadOlder) and prepends it. To keep what the user is looking at pinned,
  // the scroll position is restored after the DOM grows: scrollTop = the
  // scrollHeight delta + the previous offset. The anchor is captured when
  // the fetch triggers and only consumed once the first row id actually
  // changed (the prepend landed); unrelated list updates (a live arrival)
  // leave it pending, and a chat switch discards it.
  const restoreScrollRef = useRef<{ height: number; top: number; firstId: number | null } | null>(null);
  const restoreChatRef = useRef<string | null>(null);

  const onScrollHistory = () => {
    const el = scrollRef.current;
    if (!el || !activeChat) return;
    if (el.scrollTop > 48) return;
    if (historyLoading[activeChat.id] || historyExhausted[activeChat.id]) return;
    const current = messages[activeChat.id] ?? [];
    restoreScrollRef.current = {
      height: el.scrollHeight,
      top: el.scrollTop,
      firstId: current.length ? current[0].id : null,
    };
    restoreChatRef.current = activeChat.id;
    loadOlder(activeChat.id);
  };

  useLayoutEffect(() => {
    // A pending anchor from the previous chat is meaningless here.
    if (restoreChatRef.current !== (activeChat?.id ?? null)) {
      restoreChatRef.current = activeChat?.id ?? null;
      restoreScrollRef.current = null;
      return;
    }
    const restore = restoreScrollRef.current;
    const el = scrollRef.current;
    if (!el || !restore || !activeChat) return;
    const current = messages[activeChat.id] ?? [];
    if (!current.length || current[0].id === restore.firstId) return;
    restoreScrollRef.current = null;
    el.scrollTop = el.scrollHeight - restore.height + restore.top;
  }, [messages, activeChat?.id]);

  useEffect(() => {
    if (activeChat?.type === 'group' && activeChat.groupId) {
      api.getGroupMembers(activeChat.groupId).then(setMembers).catch(() => setMembers([]));
    } else {
      setMembers([]);
      setShowMembers(false);
    }
  }, [activeChat, rosterTick]);

  // Leaving a chat resets the multi-select session state and local expansion.
  useEffect(() => {
    setSelectMode(false);
    setSelectedIds(new Set());
    setExpandedRuns(new Set());
  }, [activeChat?.id]);

  // Close the context menu on outside click, any scroll, or Escape (the
  // only context-menu behavior fix allowed in the v0.9.0 cycle: previously
  // Escape was ignored and the menu lingered until a click or scroll).
  useEffect(() => {
    if (!ctx) return;
    const close = () => setCtx(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') close();
    };
    window.addEventListener('click', close);
    window.addEventListener('scroll', close, true);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('click', close);
      window.removeEventListener('scroll', close, true);
      window.removeEventListener('keydown', onKey);
    };
  }, [ctx]);

  // Escape cancels a half-finished reply or edit (context menu handles its own).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || ctx) return;
      if (editing) {
        setEditing(null);
        changeDraft('');
      } else if (replyTo) {
        setReplyTo(null);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  if (!activeChat) {
    return (
      <div className="flex-1 flex flex-col items-center justify-center text-text-secondary gap-3">
        <div className="text-6xl opacity-40">💬</div>
        <p className="text-sm">{t('app.tagline')}</p>
      </div>
    );
  }

  const send = async () => {
    const text = draft.trim();
    if (!text || sending) return;
    // Editing an existing text message: save in place (no new bubble).
    if (editing) {
      if (text === editing.content.trim()) {
        setEditing(null);
        changeDraft('');
        return;
      }
      setSending(true);
      try {
        await api.editMessage(editing.id, text);
        setEditing(null);
        changeDraft('');
        pickedMentionsRef.current.clear();
      } catch (e) {
        const msg = String(e);
        showToast(
          msg === 'edit_forbidden'
            ? t('chat.editForbidden')
            : msg === 'edit_recalled'
              ? t('chat.recallOwn')
              : msg,
          'err',
        );
      } finally {
        setSending(false);
      }
      return;
    }
    // A leading '/' is NEVER sent as a chat message — it always routes to
    // the backend command dispatcher (native Rust core or WASM plugin).
    if (text.startsWith('/')) {
      const sp = text.indexOf(' ');
      const cmd = (sp === -1 ? text : text.slice(0, sp)).replace(/^\//, '').toLowerCase();
      const args = sp === -1 ? '' : text.slice(sp + 1).trim();
      setSending(true);
      changeDraft('');
      setSlashOpen(false);
      closeMention();
      try {
        const out = await api.executeCommand(cmd, args, activeChat.id);
        if (out.reload) loadMessages(activeChat.id).catch(() => {});
        if (out.note) showToast(t(out.note), 'ok');
      } catch (e) {
        const s = String(e);
        showToast(
          s.includes('unknown_command')
            ? t('command.unknown', { cmd })
            : s,
          'err',
        );
        changeDraft(text); // let the user fix the input and retry
      } finally {
        setSending(false);
      }
      return;
    }
    // 助手还没完成设置（接口地址 / 模型名 / API Key）：先引导去设置，不把
    // 这条消息发出去换回一句"收到：xxx"。草稿原样留着，配好回来接着发。
    if (assistantNeedsSetup) {
      setGuideHit((n) => n + 1);
      showToast(t('assistant.setupBlocked'), 'ok', 3500);
      return;
    }
    // Resolve the confirmed @-picks that survived editing into Peer IDs
    // (metadata.mentions; "all" = @所有人).
    const mentions: string[] = [];
    for (const [display, id] of pickedMentionsRef.current) {
      if (text.includes(`@${display}`) && !mentions.includes(id)) mentions.push(id);
    }
    setSending(true);
    changeDraft('');
    closeMention();
    try {
      const row = await api.sendMessage(
        activeChat.id,
        activeChat.type,
        text,
        mentions.length ? mentions : undefined,
        replyTo?.id ?? null,
      );
      pickedMentionsRef.current.clear();
      setReplyTo(null);
      // Friendly offline notice: the backend already queued the message for
      // redelivery — the bubble's ⏳ shows it hasn't gone out yet.
      if (activeChat.type === 'direct' && row?.queued) {
        showToast(t('chat.peerOfflineQueued'), 'ok', 4000);
      }
    } catch (e) {
      const msg = String(e);
      showToast(msg === 'not_friend' ? t('friends.notFriend') : msg, 'err');
      // The backend refused the send outright (peer removed us, group
      // disbanded, …) — nothing entered the pipeline. Park the text as a
      // red-❗ row the user can click to retry; the draft was already
      // cleared, so this preserves the typed content.
      addFailedSend(activeChat.id, text, mentions.length ? mentions : undefined);
    } finally {
      setSending(false);
    }
  };

  /** Retry a failed send: a plain fresh send of the same content. Success
   *  drops the ❗ row (the real message arrives via the new-message event);
   *  failure keeps it and shows the error again. */
  const retryFailedSend = async (f: FailedSend) => {
    if (!activeChat || sending) return;
    if (assistantNeedsSetup) {
      setGuideHit((n) => n + 1);
      showToast(t('assistant.setupBlocked'), 'ok', 3500);
      return;
    }
    try {
      const row = await api.sendMessage(
        activeChat.id,
        activeChat.type,
        f.content,
        f.mentions?.length ? f.mentions : undefined,
      );
      removeFailedSend(f.chatId, f.localId);
      if (activeChat.type === 'direct' && row?.queued) {
        showToast(t('chat.peerOfflineQueued'), 'ok', 4000);
      }
    } catch (e) {
      const msg = String(e);
      showToast(msg === 'not_friend' ? t('friends.notFriend') : msg, 'err');
    }
  };

  const attachFile = async () => {
    const selected = await open({ multiple: false });
    if (!selected || typeof selected !== 'string') return;
    try {
      if (activeChat.type === 'group') {
        await api.sendGroupFile(activeChat.id, selected);
      } else {
        await api.sendFile(activeChat.id, selected);
      }
    } catch (e) {
      const msg = String(e);
      if (!msg.includes('cancelled')) showToast(msg, 'err');
    }
  };

  const isPending = (m: MessageRow) =>
    m.sender_peer_id !== profile?.peer_id &&
    !!m.transfer_id &&
    (m.file_status === 'pending' || (!m.file_status && !m.transfer_path));

  const downloadFile = async (m: MessageRow) => {
    if (!m.transfer_id) return;
    try {
      const ok = await confirm(t('files.warningBody'), {
        title: t('files.warningTitle'),
        kind: 'warning',
        okLabel: t('files.downloadConfirm'),
        cancelLabel: t('files.downloadCancel'),
      });
      if (!ok) return;

      const dest = await save({
        title: t('files.saveDialogTitle'),
        defaultPath: m.file_name ?? 'file',
      });
      if (!dest || typeof dest !== 'string') return;

      await api.acceptFileTransfer(m.transfer_id, dest);
      showToast(t('files.saved'));
    } catch (e) {
      showToast(`${t('files.downloadFailed')}: ${e}`, 'err');
    }
  };

  const declineFile = async (m: MessageRow) => {
    if (!m.transfer_id) return;
    try {
      await api.declineFileTransfer(m.transfer_id);
      showToast(t('files.declinedMsg'));
    } catch (e) {
      showToast(`${t('files.declineFailed')}: ${e}`, 'err');
    }
  };

  const openFile = async (m: MessageRow) => {
    const path = m.transfer_path;
    if (!path) return;
    try {
      await openPath(path);
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const openFolder = async (m: MessageRow) => {
    const path = m.transfer_path;
    if (!path) return;
    try {
      await revealItemInDir(path);
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const saveAs = async (m: MessageRow) => {
    const path = m.transfer_path;
    if (!path) return;
    const dest = await save({
      title: t('files.saveDialogTitle'),
      defaultPath: m.file_name ?? 'file',
    });
    if (!dest || typeof dest !== 'string') return;
    try {
      await copyFile(path, dest);
      showToast(t('files.saved'));
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  // Fullscreen preview: shows the original via the backend's read_image_data
  // (falls back to the embedded thumbnail when the file isn't local).
  const openImage = (m: MessageRow) => setLightbox(m);

  // Shared bubble-text copy (hover bar + right-click menu both land here;
  // feedback toast mirrors the settings copy button).
  const copyMsgText = async (m: MessageRow) => {
    try {
      await api.copyText(m.content ?? '');
      showToast(t('common.copied'), 'ok');
    } catch (e) {
      // 复制失败必须说出来：静默失败等于没复制，用户下一步会粘出上一次的东西。
      showToast(String(e), 'err');
    }
  };

  const retryMessage = async (m: MessageRow) => {
    try {
      await api.retryMessage(m.id);
    } catch (e) {
      showToast(sendErrorText(e), 'err');
    }
  };

  const retryFile = async (m: MessageRow) => {
    if (!m.transfer_id) return;
    try {
      await api.retryFileTransfer(m.transfer_id);
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const cancelFile = async (m: MessageRow) => {
    if (!m.transfer_id) return;
    try {
      await api.abortFileTransfer(m.transfer_id);
      showToast(t('files.cancelled'), 'ok', 2000);
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const previewOf = (m: MessageRow) =>
    m.content_type === 'text'
      ? m.content
      : m.content_type === 'image'
        ? `🖼 ${m.file_name ?? ''}`
        : m.content_type === 'file'
          ? `📄 ${m.file_name ?? ''}`
          : m.content;

  const startReply = (m: MessageRow) => {
    if (m.is_recalled) return;
    setEditing(null);
    setReplyTo(m);
    taRef.current?.focus();
  };

  const startEdit = (m: MessageRow) => {
    if (!profile || m.sender_peer_id !== profile.peer_id) return;
    if (m.is_recalled || m.content_type !== 'text') return;
    setReplyTo(null);
    setEditing(m);
    changeDraft(m.content);
    requestAnimationFrame(() => taRef.current?.focus());
  };

  const jumpToQuote = (quoteId: string) => {
    const target = list.find((m) => m.msg_id === quoteId || `#${m.id}` === quoteId);
    if (!target) {
      showToast(t('chat.quoteMissing'), 'ok', 2500);
      return;
    }
    const el = scrollRef.current?.querySelector<HTMLElement>(`[data-mid="${target.id}"]`);
    if (!el) return;
    el.scrollIntoView({ behavior: 'smooth', block: 'center' });
    el.classList.add('search-flash');
    setTimeout(() => el.classList.remove('search-flash'), 1600);
  };

  // Drag files from the OS onto the window → send to the open conversation.
  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    getCurrentWebview()
      .onDragDropEvent((event) => {
        const p = event.payload;
        if (p.type === 'enter' || p.type === 'over') {
          setDragOver(true);
        } else if (p.type === 'leave') {
          setDragOver(false);
        } else if (p.type === 'drop') {
          setDragOver(false);
          const chat = useAppStore.getState().activeChat;
          if (!chat) return;
          void (async () => {
            for (const path of p.paths) {
              try {
                if (chat.type === 'group') await api.sendGroupFile(chat.id, path);
                else await api.sendFile(chat.id, path);
              } catch (e) {
                const msg = String(e);
                if (!msg.includes('cancelled')) showToast(msg, 'err');
              }
            }
          })();
        }
      })
      .then((fn) => {
        if (alive) unlisten = fn;
        else fn();
      })
      .catch(() => {});
    return () => {
      alive = false;
      unlisten?.();
    };
  }, [showToast]);

  // Paste an image from the clipboard straight into the conversation.
  const onPasteImage = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    const files = Array.from(e.clipboardData?.files ?? []).filter(
      (f) => f.type === 'image/png' || f.type === 'image/jpeg',
    );
    if (!files.length) return;
    e.preventDefault();
    for (const f of files) {
      const reader = new FileReader();
      reader.onload = async () => {
        try {
          const ext = f.type === 'image/png' ? 'png' : 'jpg';
          await api.sendPastedImage(
            activeChat.id,
            activeChat.type,
            String(reader.result ?? ''),
            ext,
          );
        } catch (err) {
          showToast(String(err), 'err');
        }
      };
      reader.readAsDataURL(f);
    }
  };

  const exportChat = async () => {
    if (!activeChat) return;
    const dest = await save({
      title: t('chat.exportTitle'),
      defaultPath: `${activeChat.name || 'chat'}.zip`,
      filters: [{ name: 'ZIP', extensions: ['zip'] }],
    });
    if (!dest || typeof dest !== 'string') return;
    try {
      await api.exportChatZip(activeChat.id, activeChat.name, dest);
      showToast(t('chat.exported'), 'ok');
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  const openCtxMenu = (e: React.MouseEvent, m: MessageRow) => {
    e.preventDefault();
    setCtx({ x: e.clientX, y: e.clientY, msg: m });
  };

  // Only our OWN messages, not yet recalled and sent within the last
  // 2 minutes show the "Recall" entry (the backend re-validates all of it;
  // invalid timestamps (NaN) fail closed).
  const canRecall = (m: MessageRow) =>
    !!profile &&
    m.sender_peer_id === profile.peer_id &&
    !m.is_recalled &&
    Date.now() - new Date(m.timestamp).getTime() <= RECALL_WINDOW_MS;

  const recallMsg = async (m: MessageRow) => {
    try {
      // The backend emits `message-recalled`; the store flips the row.
      await api.recallMessage(m.id);
    } catch (e) {
      const s = String(e);
      showToast(
        s.includes('recall_expired')
          ? t('chat.recallExpired')
          : s.includes('recall_forbidden')
            ? t('chat.recallForbidden')
            : s,
        'err',
      );
    }
  };

  const ctxItems = () => {
    if (!ctx) return [];
    const m = ctx.msg;
    const items: { label: string; action: () => void; danger?: boolean }[] = [];
    if (!m.is_recalled) {
      items.push({ label: t('chat.replyAction'), action: () => startReply(m) });
      if (m.sender_peer_id === profile?.peer_id && m.content_type === 'text') {
        items.push({ label: t('chat.editAction'), action: () => startEdit(m) });
      }
    }
    // PC muscle memory (P2-5): right-click copy for plain-text bubbles.
    // Image/file rows hide the entry — there is no text payload to copy
    // (the file actions below cover them).
    if (m.content_type === 'text') {
      items.push({
        label: t('common.copy'),
        action: () => {
          void copyMsgText(m);
        },
      });
      // Forwarding copies the text itself; a recalled row has none left.
      if (!m.is_recalled) {
        items.push({ label: t('chat.forward'), action: () => setForwarding(m) });
      }
    }
    if (m.sender_peer_id === profile?.peer_id && m.transfer_id) {
      const inFlight =
        m.file_status === 'waiting' ||
        m.file_status === 'pending' ||
        m.file_status === 'accepted' ||
        m.file_status === 'active';
      const failed =
        m.file_status === 'failed' ||
        m.file_status === 'timeout' ||
        m.file_status === 'declined' ||
        m.file_status === 'cancelled';
      if (inFlight) items.push({ label: t('files.cancel'), action: () => cancelFile(m), danger: true });
      if (failed) items.push({ label: t('files.retry'), action: () => retryFile(m) });
    }
    if (isPending(m)) {
      items.push({ label: t('files.download'), action: () => downloadFile(m) });
      items.push({ label: t('files.decline'), action: () => declineFile(m), danger: true });
    } else if (m.transfer_path) {
      items.push({ label: t('files.openFile'), action: () => openFile(m) });
      items.push({ label: t('files.saveAsFile'), action: () => saveAs(m) });
      items.push({ label: t('files.openFolder'), action: () => openFolder(m) });
    }
    if (canRecall(m)) {
      items.push({ label: t('chat.recall'), action: () => recallMsg(m) });
    }
    items.push({ label: t('chat.multiSelect'), action: () => enterSelect(m) });
    return items;
  };

  const onCtxAction = (action: () => void) => {
    setCtx(null);
    action();
  };

  // One shared bubble renderer (menu/open disabled inside multi-select;
  // copy + telemetry stay available in every mode).
  const bubble = (m: MessageRow, opts?: { noMenu?: boolean }) => (
    <MessageBubble
      msg={m}
      own={m.sender_peer_id === profile?.peer_id}
      t={t}
      onContextMenu={opts?.noMenu ? () => {} : openCtxMenu}
      onOpenFile={opts?.noMenu ? () => {} : openFile}
      onOpenImage={opts?.noMenu ? () => {} : openImage}
      onCopyText={(x) => {
        void copyMsgText(x);
      }}
      onForward={(x) => {
        if (!x.is_recalled) setForwarding(x);
      }}
      devMode={devMode}
      onOpenTelemetry={setTelemetryMsg}
      onRetryMessage={retryMessage}
      onRetryFile={retryFile}
      onCancelFile={cancelFile}
      onReply={(x) => {
        if (!opts?.noMenu) startReply(x);
      }}
      onEdit={(x) => {
        if (!opts?.noMenu) startEdit(x);
      }}
      onJumpQuote={jumpToQuote}
      receiptCount={
        activeChat.type === 'group' && m.msg_id
          ? receipts[activeChat.id]?.[m.msg_id]
          : undefined
      }
    />
  );

  // --- Multi-select (message folding) ------------------------------------

  const enterSelect = (preselect?: MessageRow) => {
    setSelectMode(true);
    setSelectedIds(preselect ? new Set([preselect.id]) : new Set());
  };

  const exitSelect = () => {
    setSelectMode(false);
    setSelectedIds(new Set());
  };

  const toggleSel = (id: number) =>
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const allSelected = list.length > 0 && list.every((m) => selectedIds.has(m.id));

  const toggleSelectAll = () =>
    setSelectedIds(allSelected ? new Set() : new Set(list.map((m) => m.id)));

  const toggleRun = (key: string) =>
    setExpandedRuns((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });

  // Selected rows all already folded? Then the action button unfolds them,
  // making folding fully reversible (rows are never deleted either way).
  const selectedAllFolded =
    selectedIds.size > 0 &&
    list.filter((m) => selectedIds.has(m.id)).every((m) => m.is_folded);

  const foldSelected = async () => {
    const ids = [...selectedIds];
    if (!ids.length || !activeChat) return;
    const foldTo = !selectedAllFolded; // toggle direction
    try {
      await api.toggleFoldMessages(ids, foldTo);
      markFolded(activeChat.id, ids, foldTo);
      // Runs may merge/split after the flag flips — local expansion state is
      // keyed by run, so always drop it and let the bars recompute.
      setExpandedRuns(new Set());
      exitSelect();
    } catch (e) {
      showToast(String(e), 'err');
    }
  };

  return (
    <div className="relative flex-1 flex min-w-0">
      {/* One wallpaper for the whole chat column: it runs under the message
          stream AND under the composer, so the glass input floats on the same
          canvas as the bubbles instead of sitting on its own white bar.
          `canvas-wash` is the only background in here — header, stream and
          composer all stay transparent on purpose. */}
      <div className="canvas-wash relative flex flex-1 flex-col min-w-0">
{dragOver && (
          <div className="pointer-events-none absolute inset-0 z-40 flex items-center justify-center rounded-inherit bg-primary/10 backdrop-blur-[1px]">
            <div className="rounded-2xl border-2 border-dashed border-primary bg-surface/90 px-6 py-4 text-sm font-medium text-primary shadow">
              {t('chat.dropToSend')}
            </div>
          </div>
        )}
        {/* Header */}
        <div className="h-16 border-b flex items-center px-5 gap-3 shrink-0">
          <Avatar
            type={activeChat.type === 'direct' ? friend?.avatar_type : undefined}
            data={activeChat.type === 'direct' ? friend?.avatar_data : undefined}
            name={activeChat.name}
            size={38}
          />
          <div className="min-w-0 flex-1">
            <h2 className="font-semibold truncate">{activeChat.name}</h2>
            {activeChat.type === 'direct' && (
              <p className="text-xs text-text-secondary flex items-center gap-1">
                <span
                  className={`w-1.5 h-1.5 rounded-full ${friend?.online ? 'bg-green-500' : 'bg-slate-400'}`}
                />
                {friend?.online ? t('friends.online') : t('friends.offline')}
              </p>
            )}
            {activeChat.type === 'group' && group?.announcement && (
              <p className="text-xs text-text-secondary truncate">📢 {group.announcement}</p>
            )}
          </div>
          {/* Trailing toolbar entries (☑ multi-select, 🔔 group mute, 👥
              members) — inlined back from the removed
              ui/defaults/ChatToolbarExtra (verbatim JSX). */}
          {/* 卡 J：助手会话右侧面板的入口。工具表是宿主画的，不是插件画的。 */}
          {isAssistantChat && (
            <button
              className={`btn-secondary text-xs !px-2.5 !py-1.5 ${canvasOpen ? '!bg-primary/10' : ''}`}
              onClick={() => setCanvasOpen((v) => !v)}
              title={t('assistantTools.title')}
            >
              🧰 {t('assistantTools.entry')}
            </button>
          )}
          {/* Canvas entry: only while an enabled extension declares one. */}
          {canvasViews.length > 0 && (
            <button
              className={`btn-secondary text-xs !px-2.5 !py-1.5 ${canvasOpen ? '!bg-primary/10' : ''}`}
              onClick={() => setCanvasOpen((v) => !v)}
              title={canvasViews.map((i) => `${i.ext.name} · ${i.view.title}`).join('\n')}
            >
              🖼 {t('extensions.canvas')}
            </button>
          )}
          {/* 卡 G：贡献点。宿主画按钮，包只提供视图；点了就在下面那块面板里打开。 */}
          {headerContribs.slice(0, 4).map((c) => (
            <button
              key={`${c.ext.id}:${c.view.id}`}
              className="btn-chip text-[11px] !px-2 !py-1"
              title={`${c.ext.name} · ${c.view.title}`}
              onClick={() => {
                setCanvasPick(`${c.ext.id}:${c.view.id}`);
                setCanvasOpen(true);
              }}
            >
              ⧉ {c.title}
            </button>
          ))}
          {/* Card 19: rooms, in the open. One chip per reachable room; the
              package that owns it decides nothing about this row — the host
              drew it from the registry it built. */}
          {roomChips.slice(0, 4).map((c) => (
            <button
              key={`${c.ext.id}:${c.room.id}`}
              className="btn-chip text-[11px] !px-2 !py-1"
              title={`${c.ext.name} · ${c.room.title} · ${c.room.seats}${t('extensions.roomSeats')}`}
              onClick={() => {
                if (c.view) {
                  setCanvasPick(`${c.ext.id}:${c.view.id}`);
                  setCanvasOpen(true);
                } else {
                  showToast(t('extensions.roomNoCanvas'), 'ok');
                }
              }}
            >
              ◉ {c.room.title}
            </button>
          ))}
          <button
            className="btn-secondary text-xs !px-2.5 !py-1.5"
            onClick={exportChat}
            title={t('chat.exportTitle')}
          >
            💾
          </button>
          {!selectMode && list.length > 0 && (
            <button
              className="btn-secondary text-xs !px-2.5 !py-1.5"
              onClick={() => enterSelect()}
            >
              ☑ {t('chat.multiSelect')}
            </button>
          )}
          {/* Group mute: silent for plain messages — a mention of this
              account still forces a desktop notification through. */}
          {activeChat.type === 'group' && (
            <button
              className={`btn-secondary text-xs !px-2.5 !py-1.5 ${chatMuted ? '!bg-primary/10' : ''}`}
              onClick={() => toggleMuteChat(activeChat.id)}
              title={chatMuted ? t('chat.unmute') : t('chat.mute')}
            >
              {chatMuted ? '🔕' : '🔔'}
            </button>
          )}
          {activeChat.type === 'group' && (
            <button
              className={`btn-secondary text-xs !px-2.5 !py-1.5 ${showMembers ? '!bg-primary/10' : ''}`}
              onClick={() => setShowMembers((v) => !v)}
            >
              👥 {members.length}
            </button>
          )}
        </div>

        {/* Messages. pr-14 (56px) keeps the right-aligned hover action bar
            clear of the panel edge — icons are never clipped. */}
        <div
          ref={scrollRef}
          className="flex-1 overflow-y-auto px-5 py-4 pr-14"
          onScroll={onScrollHistory}
        >
          {historyLoading[activeChat.id] && (
            <div className="flex justify-center py-2 text-xs text-text-secondary">
              <span className="animate-pulse">{t('common.loading')}</span>
            </div>
          )}
          {list.length === 0 && failedList.length === 0 ? (
            <div className="h-full flex items-center justify-center text-sm text-text-secondary">
              {t('chat.noMessages')}
            </div>
          ) : selectMode ? (
            // Multi-select: every message (folded ones included) is listed with
            // a minimal checkbox on its left; rows are never hidden here so the
            // user can pick anything.
            list.map((m) => (
              <div
                key={m.id}
                className={`-mx-1 mb-3 flex cursor-pointer items-center gap-2 rounded-xl px-1
                            ${selectedIds.has(m.id) ? 'bg-primary/5' : ''}`}
                onClick={() => toggleSel(m.id)}
              >
                <span
                  className={`grid h-4 w-4 shrink-0 place-items-center rounded border text-[10px]
                              leading-none transition-colors ${
                                selectedIds.has(m.id)
                                  ? 'border-primary bg-primary text-white'
                                  : 'border-text-secondary/40 text-transparent'
                              }`}
                  aria-hidden
                >
                  ✓
                </span>
                {/* flex-1 keeps the bubble at its natural width — the checkbox
                    must not squeeze or re-wrap the message text. */}
                <div className="min-w-0 flex-1">{bubble(m, { noMenu: true })}</div>
              </div>
            ))
          ) : (
            // Normal mode: consecutive folded runs collapse into one
            // placeholder bar each; expanding reveals them in place.
            items.map((it) => {
              if (it.kind === 'msg') {
                return (
                  <div key={it.m.id} data-mid={it.m.id}>
                    {dividerId === it.m.id && (
                      <div
                        data-unread-divider
                        className="my-3 flex select-none items-center gap-2 px-2 text-[11px] text-red-500/80"
                      >
                        <span className="h-px flex-1 bg-red-400/40" />
                        {t('chat.unreadDivider')}
                        <span className="h-px flex-1 bg-red-400/40" />
                      </div>
                    )}
                    {bubble(it.m)}
                  </div>
                );
              }
              if (it.kind === 'day') {
                return <DayDivider key={it.key} label={it.label} />;
              }
              if (it.kind === 'fail') {
                return (
                  <FailedSendRow
                    key={it.key}
                    fail={it.fail}
                    t={t}
                    onRetry={() => retryFailedSend(it.fail)}
                  />
                );
              }
              const open = expandedRuns.has(it.key);
              return (
                <div key={it.key}>
                  <FoldBar
                    count={it.msgs.length}
                    expanded={open}
                    onToggle={() => toggleRun(it.key)}
                    t={t}
                  />
                  {open && (
                    <div className="fold-expand">
                      {it.msgs.map((m) => (
                        <div key={m.id} data-mid={m.id}>
                          {bubble(m)}
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              );
            })
          )}
          <div ref={bottomRef} />
        </div>

        {/* Multi-select floating action bar */}
        {selectMode && (
          <div
            className="panel absolute bottom-24 left-1/2 z-30 flex -translate-x-1/2
                       items-center gap-1.5 rounded-full border px-2 py-1.5 shadow-xl"
          >
            <button
              className="rounded-full px-3 py-1 text-xs transition-colors hover:bg-surface-alt"
              onClick={toggleSelectAll}
            >
              {allSelected ? t('chat.deselectAll') : t('chat.selectAll')}
            </button>
            <button
              className="rounded-full bg-primary px-3 py-1 text-xs font-medium text-white
                         transition-opacity hover:opacity-90
                         disabled:cursor-not-allowed disabled:opacity-40"
              onClick={foldSelected}
              disabled={selectedIds.size === 0}
            >
              {selectedAllFolded ? t('chat.unfoldSelected') : t('chat.foldSelected')}
            </button>
            <button
              className="rounded-full px-3 py-1 text-xs text-text-secondary transition-colors hover:bg-surface-alt"
              onClick={exitSelect}
            >
              {t('common.cancel')}
            </button>
          </div>
        )}

        {/* Transfer progress */}
        {activeTransfer && (
          <div className="px-5 pb-2">
            <div className="card px-4 py-2.5 flex items-center gap-3">
              <span className="text-xs text-text-secondary truncate flex-1">
                {activeTransfer.info.file_name ||
                  (activeTransfer.info.direction === 'outgoing'
                    ? t('files.sending')
                    : t('files.receiving'))}
              </span>
              <div className="w-40 h-1.5 bg-surface-alt rounded-full overflow-hidden">
                <div
                  className="h-full bg-primary transition-all"
                  style={{ width: `${Math.round(activeTransfer.progress * 100)}%` }}
                />
              </div>
              <span className="text-xs text-text-secondary w-10 text-right">
                {Math.round(activeTransfer.progress * 100)}%
              </span>
            </div>
          </div>
        )}

{/* Reply / edit context bar, sitting right above the composer. */}
        {(replyTo || editing) && (
          <div className="mx-4 mb-1 flex items-center gap-2 rounded-xl border bg-surface/90 px-3 py-1.5 text-xs text-text-secondary backdrop-blur">
            <span className="shrink-0 font-medium text-primary">
              {editing ? `✎ ${t('chat.editing')}` : `↩ ${t('chat.replyAction')}`}
            </span>
            <span className="min-w-0 flex-1 truncate">
              {editing
                ? editing.content
                : replyTo
                  ? `${replyTo.sender_username || t('common.unknown')}：${previewOf(replyTo)}`
                  : ''}
            </span>
            <button
              className="shrink-0 rounded px-1 text-text-secondary hover:bg-surface-alt"
              title={t('common.cancel')}
              onClick={() => {
                if (editing) {
                  setEditing(null);
                  changeDraft('');
                } else {
                  setReplyTo(null);
                }
              }}
            >
              ✕
            </button>
          </div>
        )}

        {/* Assistant setup guide: shown while the local assistant has no
            model configured. Sending is intercepted above and flashes this
            card instead of posting a message that would only echo back. */}
        {assistantNeedsSetup && (
          <div
            className={`mx-4 mb-1 rounded-xl border px-4 py-3 flex items-start gap-3 transition-all ${
              guideFlash
                ? 'border-primary bg-primary/10 ring-2 ring-primary/50'
                : 'border-amber-500/50 bg-amber-500/5'
            }`}
          >
            <span className="text-lg leading-none mt-0.5" aria-hidden>
              ⚙️
            </span>
            <div className="min-w-0 flex-1">
              <p className="text-sm font-medium">{t('assistant.setupTitle')}</p>
              <p className="text-xs text-text-secondary mt-1">{t('assistant.setupHint')}</p>
              <div className="mt-2 flex flex-wrap items-center gap-1.5">
                {[
                  t('assistant.setupStepUrl'),
                  t('assistant.setupStepModel'),
                  t('assistant.setupStepKey'),
                ].map((s, i) => (
                  <span
                    key={i}
                    className="text-[11px] px-2 py-0.5 rounded-full bg-surface-alt text-text-secondary"
                  >
                    {i + 1}. {s}
                  </span>
                ))}
              </div>
            </div>
            <button
              className="btn-primary text-xs shrink-0"
              onClick={() => openSettings('assistant')}
            >
              {t('assistant.setupAction')}
            </button>
          </div>
        )}

        {/* Input. No background and no top border: the column wallpaper runs
            straight through, so the field below is glass on the canvas.
            relative: the shared suggest popover floats above the textarea
            (@-members / /-commands — one component, two sources). */}
        <div className="relative px-4 py-3 flex items-end gap-2 shrink-0">
          {mentionOpen && mentionItems.length > 0 && (
            <SuggestPopover
              items={mentionItems}
              activeIndex={mentionIdx}
              onSelect={applyMention}
            />
          )}
          {slashOpen && slashItems.length > 0 && (
            <SuggestPopover
              items={slashItems}
              activeIndex={slashIdx}
              onSelect={applyCommand}
            />
          )}
          <button
            className="icon-btn w-9 h-9 text-lg shrink-0"
            onClick={attachFile}
            title={t('chat.attachFile')}
          >
            📎
          </button>
          <textarea
            ref={taRef}
            className="input-field resize-none max-h-32 flex-1"
            rows={1}
            placeholder={t('chat.typeMessage')}
            value={draft}
            onChange={(e) =>
              onDraftChange(e.target.value, e.target.selectionStart ?? e.target.value.length)
            }
            onKeyDown={onComposerKeyDown}
            onPaste={onPasteImage}
          />
          <button className="btn-primary shrink-0" onClick={send} disabled={!draft.trim() || sending}>
            {editing ? t('chat.saveEdit') : t('chat.send')}
          </button>
        </div>
      </div>

      {/* Context menu */}
      {ctx && ctxItems().length > 0 && (
        <div
          ref={ctxMenuRef}
          className="panel fixed z-50 border rounded-xl shadow-lg py-1 min-w-40"
          style={{ left: ctx.x, top: ctx.y }}
          onClick={(e) => e.stopPropagation()}
        >
          {ctxItems().map((it, i) => (
            <button
              key={i}
              className={`w-full text-left px-4 py-2 text-sm hover:bg-surface-alt ${
                it.danger ? 'text-red-600' : ''
              }`}
              onClick={() => onCtxAction(it.action)}
            >
              {it.label}
            </button>
          ))}
        </div>
      )}

      {/* Fullscreen image viewer (original via backend, Esc/click to close) */}
      {lightbox && <ImageLightbox msg={lightbox} onClose={() => setLightbox(null)} />}

      {/* Forward target picker (friends + groups, click sends) */}
      {forwarding && <ForwardPicker msg={forwarding} onClose={() => setForwarding(null)} />}

      {/* Dev-mode message telemetry sidebar (ℹ entry on the hover bar) */}
      {telemetryMsg && (
        <TelemetryPanel msg={telemetryMsg} onClose={() => setTelemetryMsg(null)} />
      )}

      {/* Canvas container: host-drawn panel, extension fills the inside. */}
      {canvasOpen && (canvasShown || isAssistantChat) && (
        <div className="panel w-[380px] border-l shrink-0 flex flex-col min-h-0">
          <div className="flex items-center gap-2 px-3 py-1.5 border-b shrink-0">
            <span className="text-[11px] text-text-secondary truncate flex-1">
              {canvasShown
                ? `${canvasShown.ext.name} · ${canvasShown.view.title}`
                : `${activeChat.name} · ${t('assistantTools.title')}`}
            </span>
            <button
              className="text-[11px] px-1.5 rounded hover:bg-surface-alt"
              onClick={() => setCanvasOpen(false)}
              title={t('common.close')}
            >
              ✕
            </button>
          </div>
          {/* 卡 J：助手会话里先画工具表；同一个面板还能接着放包贡献的视图。 */}
          {isAssistantChat && <AssistantToolsPanel />}
          {canvasShown && (
            <ExtensionFrame
              key={`${canvasShown.ext.id}:${canvasShown.view.id}:${activeChat.id}`}
              extensionId={canvasShown.ext.id}
              viewId={canvasShown.view.id}
              src={canvasShown.view.url}
              title={canvasShown.view.title}
              fill
              rooms={canvasShown.ext.realtime}
              services={canvasShown.ext.services}
              host={{ closeToTray }}
              context={{
                container: 'canvas',
                chatId: activeChat.id,
                chatType: activeChat.type,
                chatName: activeChat.name,
              }}
            />
          )}
        </div>
      )}

      {/* Group member panel */}
      {activeChat.type === 'group' && showMembers && (
        <div className="panel w-56 border-l shrink-0 overflow-y-auto p-3">
          <h3 className="text-xs font-semibold text-text-secondary uppercase tracking-wide px-2 mb-2">
            {t('groups.members')} ({members.length})
          </h3>
          {members.map((m) => (
            <div key={m.peer_id} className="flex items-center gap-2 px-2 py-1.5 rounded-lg hover:bg-surface-alt">
              <Avatar name={m.username} size={26} />
              <span className="text-sm truncate flex-1">{m.username || t('common.unknown')}</span>
              {m.role === 'owner' && <span className="text-[10px] text-amber-600">👑</span>}
              {m.role === 'admin' && (
                <span className="text-[10px] px-1 rounded bg-primary/10 text-primary">{t('groups.roleAdmin')}</span>
              )}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
