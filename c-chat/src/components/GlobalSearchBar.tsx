// Global search bar (window-top strip, LM Studio style): one centered
// search box spanning the whole app — a slim strip above BOTH the sidebar
// and the chat area, not inside any single panel. Typing pops a small
// floating card right below the strip with grouped results (friends,
// groups, chat history). Results are keyboard-navigable (↑/↓/Enter/Esc,
// Ctrl/⌘+K focuses the box) and each hit jumps somewhere useful — open the
// chat or scroll to the message row (flash highlight).
// (The plugins & extensions facet was removed with the plugin subsystem,
// docs/PLUGIN_EXCISION.md.)

import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { api, type GlobalSearchResults } from '../lib/api';
import { useAppStore, type ActiveChat } from '../stores/appStore';
import Avatar from './Avatar';

const EMPTY: GlobalSearchResults = { friends: [], groups: [], messages: [] };

/** One navigable result row (flattened across the three sections in display
 *  order so ↑/↓ walk exactly what the user sees). */
type Row =
  | { kind: 'friend'; idx: number }
  | { kind: 'group'; idx: number }
  | { kind: 'message'; idx: number };

export default function GlobalSearchBar() {
  const { t, i18n } = useTranslation();
  const openChat = useAppStore((s) => s.openChat);
  const jumpToMessage = useAppStore((s) => s.jumpToMessage);
  const friends = useAppStore((s) => s.friends);
  const groups = useAppStore((s) => s.groups);

  const [query, setQuery] = useState('');
  const [results, setResults] = useState<GlobalSearchResults>(EMPTY);
  const [searching, setSearching] = useState(false);
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const [focused, setFocused] = useState(false);

  const inputRef = useRef<HTMLInputElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  /** Debounce timer + response generation: only the newest query's reply
   *  may touch the state (an older slow reply must not clobber a newer one). */
  const timerRef = useRef<ReturnType<typeof setTimeout>>();
  const genRef = useRef(0);

  const trimmed = query.trim();

  // Ctrl/⌘+K focuses (and selects) the search from anywhere in the app.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        inputRef.current?.focus();
        inputRef.current?.select();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  // --- Debounced search ----------------------------------------------------
  useEffect(() => {
    clearTimeout(timerRef.current);
    if (!trimmed) {
      setResults(EMPTY);
      setSearching(false);
      setOpen(false);
      return;
    }
    setSearching(true);
    setOpen(true);
    timerRef.current = setTimeout(() => {
      const gen = ++genRef.current;
      api
        .globalSearch(trimmed)
        .then((res) => {
          if (gen !== genRef.current) return; // stale reply
          setResults(res);
          setActive(0);
        })
        .catch(() => {
          if (gen !== genRef.current) return;
          setResults(EMPTY);
        })
        .finally(() => {
          if (gen === genRef.current) setSearching(false);
        });
    }, 200);
    return () => {
      if (timerRef) clearTimeout(timerRef.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [trimmed]);

  // Flattened rows in display order (friends → groups → messages).
  const rows: Row[] = useMemo(() => {
    const out: Row[] = [];
    results.friends.forEach((_, idx) => out.push({ kind: 'friend', idx }));
    results.groups.forEach((_, idx) => out.push({ kind: 'group', idx }));
    results.messages.forEach((_, idx) => out.push({ kind: 'message', idx }));
    return out;
  }, [results]);

  const total = rows.length;

  /** Chat display name for a message hit (group topic / friend peer id →
   *  the names the sidebar already knows; fallback to the raw chat id). */
  const chatName = (chatId: string, chatType: string): { name: string; chat: ActiveChat } => {
    if (chatType === 'group') {
      const g = groups.find((x) => x.topic === chatId);
      return {
        name: g?.name ?? chatId,
        chat: { id: chatId, type: 'group', name: g?.name ?? chatId, groupId: g?.id },
      };
    }
    const f = friends.find((x) => x.peer_id === chatId);
    return {
      name: f?.username ?? chatId,
      chat: { id: chatId, type: 'direct', name: f?.username ?? chatId },
    };
  };

  const close = () => {
    setOpen(false);
    setFocused(false);
    inputRef.current?.blur();
  };

  /** Execute the hit's action: every path closes the dropdown first so the
   *  destination (chat view / settings modal) is what the user sees next. */
  const activate = async (row: Row) => {
    close();
    if (row.kind === 'friend') {
      const f = results.friends[row.idx];
      if (f) openChat({ id: f.peer_id, type: 'direct', name: f.username }).catch(() => {});
    } else if (row.kind === 'group') {
      const g = results.groups[row.idx];
      if (g) openChat({ id: g.topic, type: 'group', name: g.name, groupId: g.id }).catch(() => {});
    } else if (row.kind === 'message') {
      const m = results.messages[row.idx];
      if (m) {
        const { chat } = chatName(m.chat_id, m.chat_type);
        jumpToMessage(chat, m.id).catch(() => {});
      }
    }
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      close();
      return;
    }
    if (!open || total === 0) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      setActive((a) => {
        const next = e.key === 'ArrowDown' ? (a + 1) % total : (a - 1 + total) % total;
        // Keep the highlighted row visible while walking with the keyboard.
        panelRef.current
          ?.querySelector(`[data-row="${next}"]`)
          ?.scrollIntoView({ block: 'nearest' });
        return next;
      });
    } else if (e.key === 'Enter') {
      e.preventDefault();
      const row = rows[active];
      if (row) void activate(row);
    }
  };

  // Clicking inside the card must not blur the input (the card suppresses
  // mousedown default), so focus loss is the only "click outside" signal.
  const onBlur = (e: React.FocusEvent) => {
    if (!e.currentTarget.contains(e.relatedTarget as Node)) {
      setOpen(false);
      setFocused(false);
    }
  };

  const showCard = open && trimmed.length > 0;
  const nothing = !searching && total === 0;

  return (
    // Full-width strip across the very top of the window, above the sidebar
    // AND the chat area — the search is a global element, not panel-local.
    <div className="panel border-b h-11 shrink-0 flex items-center px-4 relative z-30" onBlur={onBlur}>
      <div className="relative w-full max-w-[560px] mx-auto">
        <span className="absolute left-3.5 top-1/2 -translate-y-1/2 text-sm text-text-secondary pointer-events-none">
          🔍
        </span>
        <input
          ref={inputRef}
          className="input-field !rounded-full !pl-9 !pr-12 !py-1.5 text-sm"
          placeholder={t('search.placeholder')}
          aria-label={t('search.placeholder')}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={onKeyDown}
          onFocus={() => {
            setFocused(true);
            if (trimmed) setOpen(true);
          }}
          spellCheck={false}
        />
        {query ? (
          <button
            className="absolute right-3 top-1/2 -translate-y-1/2 w-5 h-5 rounded-md text-text-secondary
                       hover:bg-surface-alt text-xs flex items-center justify-center transition-colors"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              setQuery('');
              inputRef.current?.focus();
            }}
            title={t('common.close')}
          >
            ✕
          </button>
        ) : (
          !focused && (
            <span
              className="absolute right-3 top-1/2 -translate-y-1/2 flex items-center gap-0.5 pointer-events-none"
              title="Ctrl K"
            >
              <kbd className="text-[10px] leading-none px-1.5 py-1 rounded-md bg-surface-alt border text-text-secondary">
                Ctrl
              </kbd>
              <kbd className="text-[10px] leading-none px-1.5 py-1 rounded-md bg-surface-alt border text-text-secondary">
                K
              </kbd>
            </span>
          )
        )}
      </div>

      {/* Small floating result card, centered under the strip — overlays
       *  the app below instead of pushing any layout around. */}
      {showCard && (
        <div
          ref={panelRef}
          className="dropdown-pop absolute left-1/2 -translate-x-1/2 top-[calc(100%+10px)]
                     w-[min(92vw,620px)] max-h-[64vh] overflow-y-auto
                     panel rounded-xl border shadow-2xl z-50"
          onMouseDown={(e) => e.preventDefault()}
        >
          {searching && total === 0 && (
            <div className="px-3 py-4 text-xs text-text-secondary text-center animate-pulse">
              {t('search.searching')}
            </div>
          )}
          {nothing && (
            <div className="px-3 py-4 text-xs text-text-secondary text-center leading-relaxed">
              {t('search.noResults', { query: trimmed })}
            </div>
          )}

          {/* -- Friends -------------------------------------------------- */}
          {results.friends.length > 0 && (
            <SearchSection title={t('friends.title')} count={results.friends.length}>
              {results.friends.map((f, idx) => {
                const row = rows.findIndex((r) => r.kind === 'friend' && r.idx === idx);
                return (
                  <ResultRow
                    key={f.peer_id}
                    row={row}
                    active={row === active}
                    onMouseEnter={() => setActive(row)}
                    onClick={() => void activate({ kind: 'friend', idx })}
                  >
                    <div className="relative shrink-0">
                      <Avatar type={f.avatar_type} data={f.avatar_data} name={f.username} size={30} />
                      <span
                        className={`absolute -bottom-0.5 -right-0.5 w-2 h-2 rounded-full border-2 border-surface ${
                          f.online ? 'bg-green-500' : 'bg-slate-400'
                        }`}
                      />
                    </div>
                    <div className="min-w-0 flex-1">
                      <div className="text-sm truncate">{f.username}</div>
                      <div className="text-[11px] text-text-secondary font-mono truncate">
                        {f.peer_id.slice(0, 16)}…
                      </div>
                    </div>
                  </ResultRow>
                );
              })}
            </SearchSection>
          )}

          {/* -- Groups --------------------------------------------------- */}
          {results.groups.length > 0 && (
            <SearchSection title={t('groups.title')} count={results.groups.length}>
              {results.groups.map((g, idx) => {
                const row = rows.findIndex((r) => r.kind === 'group' && r.idx === idx);
                return (
                  <ResultRow
                    key={g.topic}
                    row={row}
                    active={row === active}
                    onMouseEnter={() => setActive(row)}
                    onClick={() => void activate({ kind: 'group', idx })}
                  >
                    <span className="shrink-0 w-[30px] h-[30px] rounded-xl bg-primary/10 text-primary flex items-center justify-center text-sm">
                      👥
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="text-sm truncate">{g.name}</div>
                      <div className="text-[11px] text-text-secondary truncate">
                        {t('groups.memberCount', { count: g.member_count })}
                      </div>
                    </div>
                  </ResultRow>
                );
              })}
            </SearchSection>
          )}

          {/* -- Chat history --------------------------------------------- */}
          {results.messages.length > 0 && (
            <SearchSection title={t('search.messages')} count={results.messages.length}>
              {results.messages.map((m, idx) => {
                const row = rows.findIndex((r) => r.kind === 'message' && r.idx === idx);
                const { name } = chatName(m.chat_id, m.chat_type);
                const badge = m.content_type === 'image'
                  ? t('search.typeImage')
                  : m.content_type === 'file'
                    ? t('search.typeFile')
                    : '';
                const time = (() => {
                  const d = new Date(m.timestamp);
                  return isNaN(d.getTime())
                    ? ''
                    : d.toLocaleString(i18n.language, {
                        month: 'numeric',
                        day: 'numeric',
                        hour: '2-digit',
                        minute: '2-digit',
                      });
                })();
                return (
                  <ResultRow
                    key={m.id}
                    row={row}
                    active={row === active}
                    onMouseEnter={() => setActive(row)}
                    onClick={() => void activate({ kind: 'message', idx })}
                  >
                    <span className="shrink-0 w-[30px] h-[30px] rounded-xl bg-surface-alt flex items-center justify-center text-sm">
                      💬
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5 text-[11px] text-text-secondary">
                        <span className="truncate">{name}</span>
                        <span>·</span>
                        <span className="truncate">{m.sender_username}</span>
                        {time && (
                          <>
                            <span>·</span>
                            <span className="shrink-0">{time}</span>
                          </>
                        )}
                      </div>
                      <div className="text-sm leading-snug line-clamp-2 break-all">
                        {badge && <span className="text-primary mr-1">[{badge}]</span>}
                        <Highlight text={m.snippet} needle={trimmed} />
                      </div>
                    </div>
                  </ResultRow>
                );
              })}
            </SearchSection>
          )}
        </div>
      )}
    </div>
  );
}

/** One result section: uppercase header with the hit count, then rows. */
function SearchSection({
  title,
  count,
  children,
}: {
  title: string;
  count: number;
  children: React.ReactNode;
}) {
  return (
    <div className="py-1.5 first:pt-1 border-b last:border-b-0 border-surface-alt/60">
      <div className="px-3 py-1 text-[11px] font-semibold text-text-secondary uppercase tracking-wide flex items-center gap-1.5">
        {title}
        <span className="text-text-secondary/60 normal-case">{count}</span>
      </div>
      {children}
    </div>
  );
}

/** Hoverable / keyboard-highlighted result row. */
function ResultRow({
  row,
  active,
  onMouseEnter,
  onClick,
  children,
}: {
  row: number;
  active: boolean;
  onMouseEnter: () => void;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <div
      data-row={row}
      className={`flex items-center gap-2.5 mx-1.5 px-2 py-1.5 rounded-lg cursor-pointer transition-colors ${
        active ? 'bg-primary/10' : 'hover:bg-surface-alt'
      }`}
      onMouseEnter={onMouseEnter}
      onClick={onClick}
    >
      {children}
    </div>
  );
}

/** Bold every case-insensitive occurrence of `needle` inside `text`. */
function Highlight({ text, needle }: { text: string; needle: string }) {
  if (!needle) return <>{text}</>;
  const parts: (string | React.ReactNode)[] = [];
  const lower = text.toLowerCase();
  const nl = needle.toLowerCase();
  let pos = 0;
  let key = 0;
  for (;;) {
    const at = lower.indexOf(nl, pos);
    if (at < 0) break;
    if (at > pos) parts.push(text.slice(pos, at));
    parts.push(
      <b key={key++} className="text-primary font-semibold">
        {text.slice(at, at + needle.length)}
      </b>,
    );
    pos = at + needle.length;
  }
  if (pos < text.length) parts.push(text.slice(pos));
  return <>{parts}</>;
}
