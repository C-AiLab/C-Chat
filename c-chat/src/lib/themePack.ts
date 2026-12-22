// Theme-pack helpers shared by the extensions card, the appearance settings
// and the bridge (`cc:theme.apply`). The host validates every colour the same
// way the Rust installer does: literal hex only, closed backdrop vocabulary,
// and a contrast check before a surface/ink pair may repaint the window.

import type { ExtensionThemeInfo } from './api';
import type { ThemePack } from '../stores/appStore';

export const KNOWN_BACKDROPS = ['stars', 'meteor'] as const;
export const MIN_THEME_CONTRAST = 4.5;
export const MAX_THEME_NAME = 16;

/** `#abc` / `#AABBCC` → lowercase `#aabbcc`, or null for anything else. */
export function parseHex(input: unknown): string | null {
  if (typeof input !== 'string') return null;
  const raw = input.trim().replace(/^#/, '');
  if (!/^[0-9a-fA-F]{3}$/.test(raw) && !/^[0-9a-fA-F]{6}$/.test(raw)) return null;
  const full =
    raw.length === 3
      ? raw
          .split('')
          .map((c) => c + c)
          .join('')
      : raw;
  return `#${full.toLowerCase()}`;
}

type Rgb = [number, number, number];

function hexRgb(hex: string): Rgb | null {
  const normal = parseHex(hex);
  if (!normal) return null;
  return [
    parseInt(normal.slice(1, 3), 16),
    parseInt(normal.slice(3, 5), 16),
    parseInt(normal.slice(5, 7), 16),
  ];
}

function triplet(c: Rgb): string {
  return `${c[0]} ${c[1]} ${c[2]}`;
}

function channelLinear(c: number): number {
  const s = c / 255;
  return s <= 0.04045 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
}

function luminance(c: Rgb): number {
  return 0.2126 * channelLinear(c[0]) + 0.7152 * channelLinear(c[1]) + 0.0722 * channelLinear(c[2]);
}

function contrastRatio(a: Rgb, b: Rgb): number {
  const la = luminance(a);
  const lb = luminance(b);
  const hi = Math.max(la, lb);
  const lo = Math.min(la, lb);
  return (hi + 0.05) / (lo + 0.05);
}

function mixRgb(a: Rgb, b: Rgb, t: number): Rgb {
  const m = (x: number, y: number) =>
    Math.round(Math.min(255, Math.max(0, x + (y - x) * t)));
  return [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])];
}

/** Build the worn pack from a declared preset indexed by the host. */
export function themePackFromDeclared(extId: string, theme: ExtensionThemeInfo): ThemePack {
  const pack: ThemePack = {
    id: extId,
    packId: theme.id || 'default',
    name: theme.name,
    primaryRgb: theme.primary_rgb,
    accentRgb: theme.accent_rgb,
  };
  if (theme.surface_rgb) {
    pack.surfaceRgb = theme.surface_rgb;
    pack.surfaceAltRgb = theme.surface_alt_rgb;
    pack.inkRgb = theme.ink_rgb;
    pack.textSecondaryRgb = theme.text_secondary_rgb;
    pack.borderRgb = theme.border_rgb;
    pack.dark = !!theme.dark;
  }
  if (theme.backdrop) pack.backdrop = theme.backdrop;
  return pack;
}

export interface CustomThemeInput {
  name?: unknown;
  primary?: unknown;
  accent?: unknown;
  surface?: unknown;
  ink?: unknown;
  backdrop?: unknown;
}

/**
 * Validate colours pushed live by a package's own view (`cc:theme.apply`).
 * Mirrors the Rust installer rules; the host derives the neutral palette and
 * rejects a surface/ink pair whose contrast is below 4.5:1.
 */
export function themePackFromCustom(
  extId: string,
  input: CustomThemeInput,
  fallbackName: string,
): { ok: true; pack: ThemePack } | { ok: false; error: string } {
  const primary = parseHex(input.primary);
  if (!primary) return { ok: false, error: 'primary must be #RGB or #RRGGBB' };
  const accent = parseHex(input.accent);
  if (!accent) return { ok: false, error: 'accent must be #RGB or #RRGGBB' };
  const hasSurface = input.surface !== undefined && input.surface !== null && input.surface !== '';
  const hasInk = input.ink !== undefined && input.ink !== null && input.ink !== '';
  if (hasSurface !== hasInk) {
    return { ok: false, error: '`surface` and `ink` must be set together' };
  }
  let surfaceHex = '';
  let inkHex = '';
  if (hasSurface && hasInk) {
    const s = parseHex(input.surface);
    const k = parseHex(input.ink);
    if (!s) return { ok: false, error: 'surface must be #RGB or #RRGGBB' };
    if (!k) return { ok: false, error: 'ink must be #RGB or #RRGGBB' };
    const sRgb = hexRgb(s)!;
    const kRgb = hexRgb(k)!;
    const ratio = contrastRatio(sRgb, kRgb);
    if (ratio < MIN_THEME_CONTRAST) {
      return {
        ok: false,
        error: `surface/ink contrast is ${ratio.toFixed(1)}:1, needs at least ${MIN_THEME_CONTRAST}:1`,
      };
    }
    surfaceHex = s;
    inkHex = k;
  }
  let backdrop = '';
  if (input.backdrop !== undefined && input.backdrop !== null && input.backdrop !== '') {
    if (typeof input.backdrop !== 'string' || !(KNOWN_BACKDROPS as readonly string[]).includes(input.backdrop)) {
      return { ok: false, error: 'backdrop must be one of stars, meteor' };
    }
    backdrop = input.backdrop;
  }
  const rawName = typeof input.name === 'string' ? input.name.trim() : '';
  const name = Array.from(rawName || fallbackName).slice(0, MAX_THEME_NAME).join('');

  const pack: ThemePack = {
    id: extId,
    packId: 'custom',
    name,
    primaryRgb: triplet(hexRgb(primary)!),
    accentRgb: triplet(hexRgb(accent)!),
  };
  if (surfaceHex && inkHex) {
    const sRgb = hexRgb(surfaceHex)!;
    const kRgb = hexRgb(inkHex)!;
    const dark = luminance(sRgb) < 0.3;
    const alt = dark ? mixRgb(sRgb, [0, 0, 0], 0.22) : mixRgb(sRgb, kRgb, 0.035);
    const secondary = mixRgb(kRgb, sRgb, 0.35);
    const border = mixRgb(kRgb, sRgb, 0.14);
    pack.surfaceRgb = triplet(sRgb);
    pack.surfaceAltRgb = triplet(alt);
    pack.inkRgb = triplet(kRgb);
    pack.textSecondaryRgb = triplet(secondary);
    pack.borderRgb = triplet(border);
    pack.dark = dark;
  }
  if (backdrop) pack.backdrop = backdrop;
  return { ok: true, pack };
}