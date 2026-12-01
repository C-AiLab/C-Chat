// Avatar renderer: 8x8 pixel art grid, uploaded image, or initial fallback

interface AvatarProps {
  type?: string;
  data?: string;
  size?: number;
  name?: string;
  className?: string;
}

export function parsePixelGrid(data: string): string[] {
  try {
    const parsed = JSON.parse(data);
    if (Array.isArray(parsed) && parsed.length === 64) return parsed.map((c) => c ?? '');
  } catch {
    /* fall through */
  }
  return Array(64).fill('');
}

export default function Avatar({ type, data, size = 40, name = '?', className = '' }: AvatarProps) {
  const rounded = 'rounded-xl';

  if (type === 'image' && data) {
    return (
      <img
        src={data}
        alt={name}
        style={{ width: size, height: size }}
        className={`${rounded} object-cover shrink-0 ${className}`}
      />
    );
  }

  if (type === 'pixel' && data) {
    const grid = parsePixelGrid(data);
    if (grid.some((c) => c)) {
      return (
        <div
          style={{ width: size, height: size }}
          className={`${rounded} overflow-hidden shrink-0 grid bg-surface-alt ${className}`}
          // 8x8 pixel grid
          // eslint-disable-next-line react/no-unknown-property
        >
          <div className="grid w-full h-full" style={{ gridTemplateColumns: 'repeat(8, 1fr)' }}>
            {grid.map((color, i) => (
              <div key={i} style={{ backgroundColor: color || 'transparent' }} />
            ))}
          </div>
        </div>
      );
    }
  }

  // Fallback: gradient initial
  const initial = (name || '?').trim().charAt(0).toUpperCase() || '?';
  return (
    <div
      style={{ width: size, height: size, fontSize: size * 0.45 }}
      className={`${rounded} shrink-0 flex items-center justify-center font-semibold text-white
                 bg-gradient-to-br from-primary to-accent ${className}`}
    >
      {initial}
    </div>
  );
}
