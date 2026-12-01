/**
 * SuggestPopover — the ONE minimal popover shared by both composer popups:
 * the @-mention member list and the /-command list. Only the data source
 * differs; layout, solid-panel styling (a dropdown card like the context
 * menu — glass is reserved for the small floating elements), scrolling cap
 * and keyboard behaviour are identical by construction (the parent owns the
 * keyboard: it feeds `activeIndex` and calls `onSelect` on Enter/Tab).
 *
 * Purely presentational: items are plain strings/ReactNodes, never markup
 * from untrusted sources. No portals, no focus stealing — it floats above
 * the composer inside the chat pane.
 */

import type { ReactNode } from 'react';

export interface SuggestItem {
  /** Stable identity (peer id / command key) returned on selection. */
  key: string;
  /** Leading glyph: an avatar for members, an icon/emoji for commands. */
  lead: ReactNode;
  /** Main label: member nickname or `/command`. */
  label: string;
  /** Secondary line: short peer id / command description. */
  hint?: string;
}

export default function SuggestPopover({
  items,
  activeIndex,
  onSelect,
}: {
  items: SuggestItem[];
  /** Index of the keyboard-highlighted row (clamped here for safety). */
  activeIndex: number;
  onSelect: (item: SuggestItem) => void;
}) {
  if (!items.length) return null;
  const idx = Math.min(Math.max(activeIndex, 0), items.length - 1);
  return (
    <div
      className="panel absolute bottom-full left-2 right-2 z-40 mb-2 max-h-[200px]
                 overflow-y-auto rounded-xl border py-1 shadow-xl"
      role="listbox"
      aria-activedescendant={`suggest-${items[idx]?.key}`}
    >
      {items.map((it, i) => (
        <button
          key={it.key}
          id={`suggest-${it.key}`}
          role="option"
          aria-selected={i === idx}
          className={`flex w-full items-center gap-2.5 px-3 py-1.5 text-left text-sm
                      transition-colors ${
                        i === idx ? 'bg-primary/10' : 'hover:bg-surface-alt'
                      }`}
          onMouseDown={(e) => {
            // mousedown (not click) so the textarea never loses focus.
            e.preventDefault();
            onSelect(it);
          }}
        >
          <span className="flex h-5 w-5 shrink-0 items-center justify-center">
            {it.lead}
          </span>
          <span className="min-w-0 flex-1 truncate font-medium">{it.label}</span>
          {it.hint && (
            <span className="max-w-[55%] truncate text-xs text-text-secondary">
              {it.hint}
            </span>
          )}
        </button>
      ))}
    </div>
  );
}
