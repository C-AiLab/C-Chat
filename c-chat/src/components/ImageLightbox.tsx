// Fullscreen image viewer for chat image bubbles.
//
// Shows the ORIGINAL image: the backend reads the local file (via the
// `read_image_data` command) and returns a data: URL — the webview's file
// scope stays untouched. Until the original resolves (or when the file is
// not on this machine yet, e.g. an undownloaded incoming image) the bubble's
// embedded thumbnail is shown instead.
//
// Interaction: Esc or a click on the dark backdrop closes; the mouse wheel
// zooms in/out (0.2x–8x); double-click toggles 1x/2x; dragging pans.

import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { api, type MessageRow } from '../lib/api';

// data-URL cache keyed by message id — the file on disk never changes.
const originalCache = new Map<number, string>();

async function resolveOriginal(msg: MessageRow): Promise<string | null> {
  if (!msg.transfer_path) return null;
  const cached = originalCache.get(msg.id);
  if (cached) return cached;
  try {
    const url = await api.readImageData(msg.id);
    originalCache.set(msg.id, url);
    return url;
  } catch {
    return null; // not downloaded / unreadable / oversized → keep thumbnail
  }
}

export default function ImageLightbox({ msg, onClose }: { msg: MessageRow; onClose: () => void }) {
  const { t } = useTranslation();
  // Thumbnail first (instant), the original swaps in once loaded.
  const [src, setSrc] = useState<string | null>(msg.thumbnail ?? null);
  const [zoom, setZoom] = useState(1);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const dragRef = useRef<{ px: number; py: number; bx: number; by: number } | null>(null);
  const overlayRef = useRef<HTMLDivElement>(null);

  // Esc closes (native listener: also fires while the img has pointer capture).
  useEffect(() => {
    let alive = true;
    resolveOriginal(msg).then((s) => {
      if (alive && s) setSrc(s);
    });
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => {
      alive = false;
      window.removeEventListener('keydown', onKey);
    };
  }, [msg, onClose]);

  // Non-passive wheel listener (React's onWheel is passive — preventDefault
  // would warn), so the page behind the overlay never scrolls while zooming.
  useEffect(() => {
    const el = overlayRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      setZoom((z) => Math.min(8, Math.max(0.2, z * (e.deltaY < 0 ? 1.2 : 1 / 1.2))));
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, []);

  const resetView = (z: number) => {
    setZoom(z);
    setPan({ x: 0, y: 0 });
  };

  return (
    <div
      ref={overlayRef}
      className="fixed inset-0 z-[100] flex touch-none select-none items-center justify-center bg-black/90"
      onClick={onClose}
    >
      {src ? (
        <img
          src={src}
          alt={msg.file_name ?? 'image'}
          className="max-h-[90vh] max-w-[90vw] object-contain"
          draggable={false}
          style={{
            transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})`,
            cursor: zoom > 1 ? 'grab' : 'zoom-in',
            transition: dragRef.current ? 'none' : 'transform 0.1s ease-out',
          }}
          onClick={(e) => e.stopPropagation()}
          onDoubleClick={(e) => {
            e.stopPropagation();
            resetView(zoom === 1 ? 2 : 1);
          }}
          onPointerDown={(e) => {
            e.stopPropagation();
            (e.target as HTMLElement).setPointerCapture(e.pointerId);
            dragRef.current = { px: e.clientX, py: e.clientY, bx: pan.x, by: pan.y };
          }}
          onPointerMove={(e) => {
            const d = dragRef.current;
            if (!d) return;
            setPan({ x: d.bx + (e.clientX - d.px), y: d.by + (e.clientY - d.py) });
          }}
          onPointerUp={() => {
            dragRef.current = null;
          }}
          onPointerCancel={() => {
            dragRef.current = null;
          }}
        />
      ) : (
        <span className="text-sm text-white/60">{t('chat.imageUnavailable')}</span>
      )}
      <span className="pointer-events-none absolute bottom-4 text-xs text-white/50">
        {t('chat.imageHint')}
      </span>
    </div>
  );
}
