// 8x8 pixel art avatar editor with color palette, undo and clear

import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { parsePixelGrid } from './Avatar';

const PALETTE = [
  '#0f172a', '#64748b', '#ef4444', '#f97316',
  '#f59e0b', '#84cc16', '#22c55e', '#14b8a6',
  '#06b6d4', '#3b82f6', '#6366f1', '#a855f7',
  '#ec4899', '#f43f5e', '#ffffff', '#8b5a2b',
];

interface PixelArtEditorProps {
  value: string; // JSON array of 64 color strings
  onChange: (json: string) => void;
}

export default function PixelArtEditor({ value, onChange }: PixelArtEditorProps) {
  const { t } = useTranslation();
  const [grid, setGrid] = useState<string[]>(() => parsePixelGrid(value));
  const [color, setColor] = useState<string>(PALETTE[9]);
  const [history, setHistory] = useState<string[][]>([]);
  const [painting, setPainting] = useState(false);

  const commit = (next: string[]) => {
    setHistory((h) => [...h.slice(-30), grid]);
    setGrid(next);
    onChange(JSON.stringify(next));
  };

  const paint = (index: number) => {
    if (grid[index] === color) return;
    const next = [...grid];
    next[index] = color;
    commit(next);
  };

  const undo = () => {
    if (history.length === 0) return;
    const prev = history[history.length - 1];
    setHistory((h) => h.slice(0, -1));
    setGrid(prev);
    onChange(JSON.stringify(prev));
  };

  const clear = () => commit(Array(64).fill(''));

  return (
    <div className="flex flex-col items-center gap-2.5 select-none">
      <div
        className="grid rounded-xl overflow-hidden border shadow-sm"
        style={{ gridTemplateColumns: 'repeat(8, 1fr)', width: 200, height: 200 }}
        onMouseLeave={() => setPainting(false)}
        onMouseUp={() => setPainting(false)}
      >
        {grid.map((cell, i) => (
          <button
            key={i}
            type="button"
            className="border-[0.5px] border-border/40 hover:ring-1 hover:ring-primary/60 transition-shadow"
            style={{ backgroundColor: cell || 'transparent', backgroundImage: cell ? undefined : 'linear-gradient(45deg, rgba(0,0,0,0.04) 25%, transparent 25%, transparent 75%, rgba(0,0,0,0.04) 75%)' }}
            onMouseDown={(e) => {
              e.preventDefault();
              setPainting(true);
              paint(i);
            }}
            onMouseEnter={() => painting && paint(i)}
          />
        ))}
      </div>

      <div className="grid grid-cols-8 gap-1">
        {PALETTE.map((c) => (
          <button
            key={c}
            type="button"
            className={`w-5 h-5 rounded-md border transition-transform ${
              color === c ? 'ring-2 ring-primary scale-110' : 'hover:scale-105'
            }`}
            style={{ backgroundColor: c }}
            onClick={() => setColor(c)}
          />
        ))}
      </div>

      <div className="flex gap-2">
        <button type="button" className="btn-secondary text-sm" onClick={undo}>
          ↩ {t('setup.undo')}
        </button>
        <button type="button" className="btn-secondary text-sm" onClick={clear}>
          {t('setup.clearCanvas')}
        </button>
      </div>
    </div>
  );
}
