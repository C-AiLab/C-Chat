// Pure helpers for the C-Chat collaboration plugin. Kept free of DOM and bridge
// code so node --test can cover them directly.

export const ROOM = 'collab';
export const CHUNK_SIZE = 1350;
export const MAX_CHUNKS = 160;
export const MAX_FRAME_CHARS = 200000;

const CODE_ALPHABET = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';
const CODE_LEN = 12;

/** FNV-1a over UTF-16 code units, mixed with a seed; 32-bit, stable. */
export function hashString(text, seed = 0x811c9dc5) {
  let h = seed >>> 0;
  for (let i = 0; i < text.length; i += 1) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h >>> 0;
}

export function randomCode() {
  const bytes = new Uint8Array(CODE_LEN);
  const c = globalThis.crypto;
  if (c && typeof c.getRandomValues === 'function') {
    c.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i += 1) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  let out = '';
  for (let i = 0; i < CODE_LEN; i += 1) {
    out += CODE_ALPHABET[bytes[i] % CODE_ALPHABET.length];
  }
  return out;
}

/** Uppercase, drop dashes and spaces, reject anything not 12 safe chars. */
export function normalizeCode(raw) {
  const clean = String(raw ?? '').toUpperCase().replace(/[^A-Z0-9]/g, '');
  if (clean.length !== CODE_LEN || [...clean].some((ch) => !CODE_ALPHABET.includes(ch))) {
    return null;
  }
  return clean;
}

export function formatCode(code) {
  const clean = normalizeCode(code) ?? String(code ?? '').toUpperCase().replace(/[^A-Z0-9]/g, '');
  return clean.replace(/(.{4})(?=.)/g, '$1-');
}

/** Deterministic session id + opaque gate derived from the invite code. */
export function sessionFromCode(input) {
  const code = typeof input === 'string' && input.length === CODE_LEN && normalizeCode(input) === input
    ? input
    : normalizeCode(input);
  if (!code) return null;
  const sid = 'c' + hashString(code, 0x811c9dc5).toString(36);
  const tag = hashString('tag:' + code, 0x9e3779b9).toString(36);
  return { code, sid, tag, display: formatCode(code) };
}

export function inviteText(code) {
  return `【协同开发】我在本机开了桌面协作，邀请码 ${formatCode(code)}。在会话里打开「协同开发 / 协作」输入邀请码即可加入看共享屏幕；申请控制需要我在电脑上确认，每次 2 分钟。`;
}

export function splitBase64(b64, size = CHUNK_SIZE) {
  const parts = [];
  for (let i = 0; i < b64.length; i += size) {
    parts.push(b64.slice(i, i + size));
  }
  return parts;
}

export function buildScreenFrames(session, frameId, jpegBase64, width, height, size = CHUNK_SIZE) {
  if (!session || typeof jpegBase64 !== 'string' || !jpegBase64) return null;
  if (jpegBase64.length > MAX_FRAME_CHARS) return null;
  const chunks = splitBase64(jpegBase64, size);
  if (chunks.length === 0 || chunks.length > MAX_CHUNKS) return null;
  return chunks.map((d, i) => ({
    t: 'scr',
    sid: session.sid,
    tag: session.tag,
    fr: frameId,
    i,
    n: chunks.length,
    d,
    ...(i === 0 ? { w: width, h: height } : {}),
  }));
}

/** Reassembles chunked JPEG frames. Returns the finished frame or null. */
export function createReassembler(maxAgeMs = 8000) {
  const pending = new Map();
  const rejected = new Map();
  return {
    push(frame, now = Date.now()) {
      if (!frame || frame.t !== 'scr') return null;
      const fr = frame.fr;
      const n = frame.n;
      if (!fr || !Number.isInteger(n) || n < 1 || n > MAX_CHUNKS) return null;
      if (!Number.isInteger(frame.i) || frame.i < 0 || frame.i >= n || typeof frame.d !== 'string') {
        return null;
      }
      if (rejected.has(fr)) return null;
      let entry = pending.get(fr);
      if (!entry) {
        entry = { parts: new Array(n), got: 0, total: 0, at: now, w: 0, h: 0 };
        pending.set(fr, entry);
      }
      if (entry.parts.length !== n) return null;
      if (entry.parts[frame.i] === undefined) {
        entry.parts[frame.i] = frame.d;
        entry.got += 1;
        entry.total += frame.d.length;
        if (entry.total > MAX_FRAME_CHARS) {
          pending.delete(fr);
          rejected.set(fr, now);
          return null;
        }
      }
      if (frame.i === 0) {
        entry.w = Number(frame.w) || 0;
        entry.h = Number(frame.h) || 0;
      }
      if (entry.got === n) {
        pending.delete(fr);
        return {
          id: fr,
          b64: entry.parts.join(''),
          width: entry.w,
          height: entry.h,
          chunks: n,
        };
      }
      return null;
    },
    sweep(now = Date.now()) {
      for (const [id, entry] of pending) {
        if (now - entry.at > maxAgeMs) pending.delete(id);
      }
      for (const [id, at] of rejected) {
        if (now - at > maxAgeMs) rejected.delete(id);
      }
    },
    get size() {
      return pending.size;
    },
  };
}

export function screenPreset(name) {
  switch (name) {
    case 'low':
      return { width: 800, quality: 35 };
    case 'high':
      return { width: 1280, quality: 55 };
    default:
      return { width: 960, quality: 45 };
  }
}

export function normalizePointer(clientX, clientY, rect) {
  if (!rect || rect.width <= 0 || rect.height <= 0) return { x: 0.5, y: 0.5 };
  const clamp = (v) => Math.max(0, Math.min(1, v));
  return {
    x: clamp((clientX - rect.left) / rect.width),
    y: clamp((clientY - rect.top) / rect.height),
  };
}

export function clampWheel(deltaY) {
  const step = Math.ceil(Math.abs(Number(deltaY) || 0) / 100);
  const dy = Math.min(3, Math.max(1, step));
  return Number(deltaY) < 0 ? dy : -dy;
}

export function peerIsStale(peer, now, ttl = 10000) {
  return !peer || typeof peer.at !== 'number' || now - peer.at > ttl;
}