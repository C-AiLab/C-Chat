/**
 * DirectiveRenderer — the card renderer for directive messages.
 *
 * Renders the backend's native slash-command cards (content_type "card")
 * and legacy `plugin:`-prefixed directive messages that still arrive over
 * the wire from peers running older builds (the content type is free-form
 * on the wire; the plugin subsystem that produced them locally was
 * removed — docs/PLUGIN_EXCISION.md).
 *
 * Security rules baked into this component:
 *   - content is treated as UNTRUSTED data, never markup (no
 *     dangerouslySetInnerHTML, no eval, ever);
 *   - only `text` and `button` rows are understood; anything else is
 *     dropped (forward-compatible: new row types render as nothing rather
 *     than crashing);
 *   - malformed JSON renders a muted fallback card, never a blank bubble;
 *   - button rows render as nothing since the excision: the plugin action
 *     path behind them (`plugin_ui_action`) no longer exists, and a button
 *     that can never work is dead UI, not a control.
 *
 * Card styles (P1, game-compat round): a card may carry
 * `"style": "squad-invite"` plus guarded squad fields (mode/map/host/
 * players/max/note) — rendered as a dedicated tactical card. Unknown
 * styles fall back to the generic title+rows layout, and every field is
 * length-capped exactly like the generic rows.
 */

import { useTranslation } from 'react-i18next';
import type { MessageRow } from '../lib/api';

// -- Directive types (hand-written guards; zero new npm dependencies) -------

interface TextRow {
  type: 'text';
  text: string;
}

interface ButtonRow {
  type: 'button';
  id: string;
  label: string;
  style?: string;
}

type DirectiveRow = TextRow | ButtonRow;

interface Directive {
  card: {
    title?: string;
    rows: DirectiveRow[];
    style?: string;
    squad?: SquadInviteFields;
  };
}

/// Guarded fields of a `squad-invite` card. Every string is capped; every
/// number is range-checked. Sent by the game plugin, treated as untrusted.
interface SquadInviteFields {
  mode: string;
  map: string;
  host: string;
  note?: string;
  players: number;
  max: number;
}

const MAX_ROWS = 16;
const MAX_TEXT = 2000;
const MAX_META = 64;
const MAX_HOST = 32;

function isTextRow(v: unknown): v is TextRow {
  if (typeof v !== 'object' || v === null) return false;
  const o = v as Record<string, unknown>;
  return o.type === 'text' && typeof o.text === 'string';
}

function isButtonRow(v: unknown): v is ButtonRow {
  if (typeof v !== 'object' || v === null) return false;
  const o = v as Record<string, unknown>;
  return o.type === 'button' && typeof o.id === 'string' && typeof o.label === 'string';
}

function capStr(v: unknown, max: number): string | undefined {
  if (typeof v !== 'string') return undefined;
  return v.length > max ? `${v.slice(0, max)}…` : v;
}

/// Parse the guarded squad-invite fields. Returns undefined unless the card
/// explicitly asks for the style AND the required fields survive the caps —
/// a half-broken invite degrades to the generic card instead of a hole.
function parseSquadInvite(c: Record<string, unknown>): SquadInviteFields | undefined {
  if (c.style !== 'squad-invite') return undefined;
  const mode = capStr(c.mode, MAX_META);
  const host = capStr(c.host, MAX_HOST);
  if (!mode || !host) return undefined;
  const players = typeof c.players === 'number' && isFinite(c.players) ? Math.max(0, Math.min(99, Math.floor(c.players))) : 0;
  const max = typeof c.max === 'number' && isFinite(c.max) ? Math.max(1, Math.min(99, Math.floor(c.max))) : 4;
  return {
    mode,
    map: capStr(c.map, MAX_META) ?? '',
    host,
    note: capStr(c.note, MAX_META),
    players,
    max,
  };
}

function parseDirective(content: string): Directive | null {
  let raw: unknown;
  try {
    raw = JSON.parse(content);
  } catch {
    return null;
  }
  if (typeof raw !== 'object' || raw === null) return null;
  const card = (raw as Record<string, unknown>).card;
  if (typeof card !== 'object' || card === null) return null;
  const c = card as Record<string, unknown>;
  const rowsRaw = Array.isArray(c.rows) ? c.rows : [];
  const rows: DirectiveRow[] = [];
  for (const r of rowsRaw) {
    if (rows.length >= MAX_ROWS) break;
    if (isTextRow(r)) {
      rows.push({ type: 'text', text: r.text.length > MAX_TEXT ? `${r.text.slice(0, MAX_TEXT)}…` : r.text });
    } else if (isButtonRow(r)) {
      rows.push({ type: 'button', id: r.id, label: r.label, style: typeof r.style === 'string' ? r.style : undefined });
    }
    // Unknown row types are ignored by design.
  }
  return {
    card: {
      title: typeof c.title === 'string' ? c.title.slice(0, 200) : undefined,
      rows,
      style: typeof c.style === 'string' ? c.style.slice(0, 32) : undefined,
      squad: parseSquadInvite(c),
    },
  };
}

/** "plugin:cc.sample.echo/reply" → "cc.sample.echo"; "card" → "" (native). */
export function pluginIdOf(contentType: string): string {
  return contentType.startsWith('plugin:')
    ? contentType.slice('plugin:'.length).split('/')[0]
    : '';
}

// -- Renderer ----------------------------------------------------------------

function DirectiveRenderer({
  directive,
  own,
}: {
  directive: Directive;
  own: boolean;
}) {
  const { t } = useTranslation();
  const { title, rows, squad, style } = directive.card;

  // -- squad-invite: the tactical squad invitation card ---------------------
  if (squad) {
    // Own-side bubbles sit on the saturated accent color, so the invite
    // renders as a dark tactical plate (the game's own panel look); other-
    // side bubbles are light, so the card uses the primary-tinted variant.
    // Both share the exact same structure.
    if (own) {
      return (
        <div className="flex flex-col gap-2 min-w-[230px]">
          <div className="rounded-xl border border-[#ff9b48]/40 bg-[#141a26]/95 px-3.5 py-3 flex flex-col gap-2 shadow-md">
            <div className="flex items-center justify-between gap-3">
              <span className="text-[10px] font-bold tracking-[0.22em] uppercase text-[#ffb46b]">
                {t('plugins.squadInvite.badge')}
              </span>
              <span className="px-1.5 py-0.5 rounded-md text-[11px] font-semibold tabular-nums bg-white/10 text-white">
                {squad.players}/{squad.max}
              </span>
            </div>
            <div className="text-[14px] font-semibold leading-snug text-white">
              {squad.mode}
              {squad.map ? <span className="opacity-70 font-normal"> · {squad.map}</span> : null}
            </div>
            <div className="text-[12px] leading-relaxed text-white/80">
              <span className="opacity-60">{t('plugins.squadInvite.host')} </span>
              {squad.host}
            </div>
            {squad.note ? (
              <div className="text-[12px] leading-relaxed italic text-white/60">{squad.note}</div>
            ) : null}
          </div>
          {title && <div className="text-[12px] font-medium">{title}</div>}
        </div>
      );
    }
    return (
      <div className="flex flex-col gap-2 min-w-[230px]">
        <div className="rounded-xl border border-primary/30 bg-primary/5 px-3.5 py-3 flex flex-col gap-2">
          <div className="flex items-center justify-between gap-3">
            <span className="text-[10px] font-bold tracking-[0.22em] uppercase text-primary">
              {t('plugins.squadInvite.badge')}
            </span>
            <span className="px-1.5 py-0.5 rounded-md text-[11px] font-semibold tabular-nums bg-primary/10 text-primary">
              {squad.players}/{squad.max}
            </span>
          </div>
          <div className="text-[14px] font-semibold leading-snug">
            {squad.mode}
            {squad.map ? <span className="opacity-70 font-normal"> · {squad.map}</span> : null}
          </div>
          <div className="text-[12px] leading-relaxed text-text-secondary">
            <span className="opacity-60">{t('plugins.squadInvite.host')} </span>
            {squad.host}
          </div>
          {squad.note ? (
            <div className="text-[12px] leading-relaxed italic text-text-secondary/80">{squad.note}</div>
          ) : null}
        </div>
        {title && <div className="text-[12px] font-medium">{title}</div>}
      </div>
    );
  }

  // -- forward: an excerpt someone passed along ------------------------------
  // Deliberately plain: a name, a rule down the left edge, and the text. No
  // avatar, no timestamp — the outer bubble already carries those for the
  // person who pressed "forward", and the card must not pretend the original
  // author is in this conversation.
  if (style === 'forward') {
    const body = rows.find((r) => r.type === 'text');
    return (
      <div
        className={`min-w-[180px] rounded-xl border-l-2 pl-3 pr-2.5 py-1.5 ${
          own ? 'border-white/40 bg-white/10' : 'border-primary/40 bg-black/[0.03]'
        }`}
      >
        <div className={`text-[10px] tracking-wide ${own ? 'text-white/70' : 'text-text-secondary'}`}>
          {title ? t('chat.forwardedFrom', { name: title }) : t('chat.forwardedMember')}
        </div>
        {body ? (
          <div className="mt-0.5 whitespace-pre-wrap text-[13px] leading-relaxed">{body.text}</div>
        ) : null}
      </div>
    );
  }

  // -- generic card (P0-a layout, unchanged) ---------------------------------
  return (
    <div className="flex flex-col gap-1.5 min-w-[180px]">
      {title && <div className="text-[13px] font-semibold">{title}</div>}
      {rows.map((row, i) =>
        row.type === 'text' ? (
          <span key={i} className="whitespace-pre-wrap text-[13px] leading-relaxed">
            {row.text}
          </span>
        ) : null,
      )}
    </div>
  );
}

// -- Bubble-level integration --------------------------------------------------

/**
 * The directive branch of MessageBubble: parses the message content as a
 * directive and renders it. (The button action path went with the plugin
 * subsystem; only display remains.)
 */
export default function PluginMessageBody({ msg, own }: { msg: MessageRow; own: boolean }) {
  const { t } = useTranslation();
  const pluginId = pluginIdOf(msg.content_type);
  const directive = parseDirective(msg.content);

  if (!directive) {
    // Unknown/corrupt directive — degrade to a compact raw view instead of
    // an empty bubble so history always shows *something*.
    return (
      <div className="flex flex-col gap-1 min-w-[160px]">
        <div className="text-[11px] font-medium opacity-70">{t('plugins.badge')}</div>
        <span className="text-[12px] opacity-80 break-all line-clamp-4">{msg.content}</span>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-1">
      <DirectiveRenderer directive={directive} own={own} />
      <div className={`text-[10px] ${own ? 'text-white/60' : 'text-text-secondary'}`}>
        {/* Native slash-command cards (content_type "card") carry no plugin
            id — they are produced by the Rust command dispatcher itself. */}
        {msg.content_type === 'card'
          ? directive.card.style === 'forward'
            ? t('chat.forwardBadge')
            : t('command.badge')
          : `${t('plugins.badge')} · ${pluginId}`}
      </div>
    </div>
  );
}
