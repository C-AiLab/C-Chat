// The sidebar container: what an extension declared as `container: "sidebar"`
// actually looks like on screen.
//
// Behaviour, not decoration:
//   * nothing appears unless at least one extension is *enabled* and declares a
//     sidebar view — an empty tab is a promise with nothing behind it;
//   * several extensions share the space through a chip row, so "add a view"
//     never means "add a tab storm";
//   * the host draws the frame (chip row + status), the extension only fills
//     the content area. That is the whole point of containers.

import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { ExtensionInfo, ExtensionViewInfo } from '../lib/api';
import ExtensionFrame from './ExtensionFrame';

export interface SidebarViewItem {
  ext: ExtensionInfo;
  view: ExtensionViewInfo;
}

export default function ExtensionSidebar({ items }: { items: SidebarViewItem[] }) {
  const { t } = useTranslation();
  const [active, setActive] = useState(0);

  // A package can disappear between renders; clamp instead of crashing.
  useEffect(() => {
    if (active >= items.length) setActive(0);
  }, [items.length, active]);

  if (items.length === 0) {
    return (
      <div className="p-4 text-[12px] text-text-secondary leading-relaxed">
        {t('extensions.noSidebarViews')}
      </div>
    );
  }

  const current = items[Math.min(active, items.length - 1)];
  return (
    <div className="flex flex-col min-h-0 flex-1">
      {items.length > 1 && (
        <div className="flex flex-wrap gap-1 px-2 py-1.5 border-b">
          {items.map((it, i) => (
            <button
              key={`${it.ext.id}:${it.view.id}`}
              className={`text-[11px] px-2 py-0.5 rounded transition-colors ${
                i === active
                  ? 'bg-primary/10 text-primary'
                  : 'text-text-secondary hover:bg-surface-alt'
              }`}
              onClick={() => setActive(i)}
              title={it.view.description || it.view.entry}
            >
              {it.view.title}
            </button>
          ))}
        </div>
      )}
      <ExtensionFrame
        extensionId={current.ext.id}
        viewId={current.view.id}
        src={current.view.url}
        title={current.view.title}
        chrome={`${current.ext.name} · ${current.view.title}`}
        rooms={current.ext.realtime}
        services={current.ext.services}
      />
    </div>
  );
}
