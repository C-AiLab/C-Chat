// Generates C-Chat app icons (PNG + ICO + ICNS) with zero dependencies.
// Run: node scripts/gen-icons.mjs
import { deflateSync } from 'node:zlib';
import { writeFileSync, mkdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..', 'src-tauri', 'icons');
mkdirSync(root, { recursive: true });

// --- minimal PNG encoder -------------------------------------------------
const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (const b of buf) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body));
  return Buffer.concat([len, body, crc]);
}

function encodePng(size, rgba) {
  const sig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  // raw scanlines with filter byte 0
  const raw = Buffer.alloc(size * (size * 4 + 1));
  for (let y = 0; y < size; y++) {
    raw[y * (size * 4 + 1)] = 0;
    rgba.copy(raw, y * (size * 4 + 1) + 1, y * size * 4, (y + 1) * size * 4);
  }
  const idat = deflateSync(raw, { level: 9 });
  return Buffer.concat([sig, chunk('IHDR', ihdr), chunk('IDAT', idat), chunk('IEND', Buffer.alloc(0))]);
}

// --- draw a chat-bubble "C" logo ------------------------------------------
function drawLogo(size) {
  const rgba = Buffer.alloc(size * size * 4);
  const s = size;
  const cx = s / 2;
  const cy = s / 2 - s * 0.04;
  const rx = s * 0.36;
  const ry = s * 0.3;
  const holeR = s * 0.13;
  const tailH = s * 0.12;

  for (let y = 0; y < s; y++) {
    for (let x = 0; x < s; x++) {
      const i = (y * s + x) * 4;
      // rounded-square background (primary blue -> indigo gradient)
      const r = s * 0.22;
      const qx = Math.max(Math.abs(x - cx) - (s / 2 - r), 0);
      const qy = Math.max(Math.abs(y - s / 2) - (s / 2 - r), 0);
      if (Math.hypot(qx, qy) > r) continue;
      const t = (x + y) / (2 * s);
      let R = Math.round(59 + (99 - 59) * t);
      let G = Math.round(130 + (102 - 130) * t);
      let B = Math.round(246 + (241 - 246) * t);

      // bubble: white ellipse
      const ex = (x - cx) / rx;
      const ey = (y - cy) / ry;
      const inBubble = ex * ex + ey * ey <= 1;
      // tail triangle at bottom-left of bubble
      const inTail =
        y > cy + ry * 0.5 &&
        y < cy + ry + tailH &&
        x > cx - rx * 0.7 &&
        x < cx - rx * 0.7 + (cy + ry + tailH - y) * 0.9;
      // "C" hole in the middle
      const inHole = Math.hypot(x - cx - s * 0.02, y - cy) <= holeR;

      if (inBubble || inTail) {
        if (inHole) {
          // hole shows background gradient
        } else {
          R = 255; G = 255; B = 255;
        }
      }
      rgba[i] = R; rgba[i + 1] = G; rgba[i + 2] = B; rgba[i + 3] = 255;
    }
  }
  return rgba;
}

// --- ICO (PNG-in-ICO, Vista style) -----------------------------------------
function encodeIco(pngBuf, size) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0); // reserved
  header.writeUInt16LE(1, 2); // type: icon
  header.writeUInt16LE(1, 4); // count
  const entry = Buffer.alloc(16);
  entry[0] = size >= 256 ? 0 : size; // width (0 = 256)
  entry[1] = size >= 256 ? 0 : size; // height
  entry.writeUInt16LE(1, 4); // planes
  entry.writeUInt16LE(32, 6); // bpp
  entry.writeUInt32LE(pngBuf.length, 8);
  entry.writeUInt32LE(22, 12); // offset
  return Buffer.concat([header, entry, pngBuf]);
}

// --- ICNS (ic07 = 128x128 PNG) ---------------------------------------------
function encodeIcns(png128) {
  const entryType = Buffer.from('ic07', 'ascii');
  const entryLen = Buffer.alloc(4);
  entryLen.writeUInt32BE(png128.length + 8);
  const totalLen = Buffer.alloc(4);
  totalLen.writeUInt32BE(png128.length + 16);
  return Buffer.concat([Buffer.from('icns', 'ascii'), totalLen, entryType, entryLen, png128]);
}

const png32 = encodePng(32, drawLogo(32));
const png128 = encodePng(128, drawLogo(128));
const png256 = encodePng(256, drawLogo(256));

writeFileSync(join(root, '32x32.png'), png32);
writeFileSync(join(root, '128x128.png'), png128);
writeFileSync(join(root, '128x128@2x.png'), png256);
writeFileSync(join(root, 'icon.ico'), encodeIco(png256, 256));
writeFileSync(join(root, 'icon.icns'), encodeIcns(png128));
console.log('Icons generated in', root);
