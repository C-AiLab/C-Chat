import test from 'node:test';
import assert from 'node:assert/strict';
import {
  ROOM,
  CHUNK_SIZE,
  normalizeCode,
  formatCode,
  randomCode,
  sessionFromCode,
  inviteText,
  buildScreenFrames,
  createReassembler,
  screenPreset,
  normalizePointer,
  clampWheel,
  peerIsStale,
} from '../src/core.js';

test('invite codes are 12 safe chars and round-trip through formatting', () => {
  assert.equal(ROOM, 'collab');
  for (let i = 0; i < 40; i += 1) {
    const code = randomCode();
    assert.match(code, /^[A-HJ-NP-Z2-9]{12}$/);
    assert.equal(normalizeCode(code), code);
    assert.equal(normalizeCode(formatCode(code)), code);
    assert.equal(formatCode(code).length, 14);
  }
  assert.equal(normalizeCode('abcd-efgh-jklm'), 'ABCDEFGHJKLM');
  assert.equal(normalizeCode('too-short'), null);
  assert.equal(normalizeCode('ABCD-EFGH-JKL0'), null, 'ambiguous 0 is rejected');
});

test('session id and gate are deterministic and wrong codes differ', () => {
  const a = sessionFromCode('abcdefghjklm');
  const b = sessionFromCode(formatCode('abcdefghjklm'));
  const c = sessionFromCode('abcdefghjkl2');
  assert.deepEqual(a, b);
  assert.notEqual(a.sid, c.sid);
  assert.notEqual(a.tag, c.tag);
  assert.match(a.sid, /^c[0-9a-z]+$/);
  assert.equal(sessionFromCode('nope'), null);
});

test('invite text carries the formatted code and describes control limits', () => {
  const text = inviteText('abcdefghjklm');
  assert.match(text, /ABCD-EFGH-JKLM/);
  assert.match(text, /2 分钟/);
  assert.ok(text.length < 500);
});

test('screen frames split under the 2048-byte bridge cap and first carries size', () => {
  const session = sessionFromCode('abcdefghjklm');
  const b64 = 'A'.repeat(CHUNK_SIZE * 2 + 33);
  const frames = buildScreenFrames(session, 7, b64, 960, 540);
  assert.equal(frames.length, 3);
  assert.equal(frames[0].i, 0);
  assert.equal(frames[0].n, 3);
  assert.equal(frames[0].w, 960);
  assert.equal(frames[0].h, 540);
  assert.equal(frames[1].w, undefined);
  assert.equal(frames.map((f) => f.d).join(''), b64);
  for (const f of frames) {
    assert.ok(new TextEncoder().encode(JSON.stringify(f)).length <= 2048);
  }
  assert.equal(buildScreenFrames(session, 8, '', 1, 1), null);
  assert.equal(buildScreenFrames(session, 9, 'B'.repeat(200001), 1, 1), null);
});

test('reassembler tolerates out-of-order chunks, drops stale frames and caps size', () => {
  const session = sessionFromCode('abcdefghjklm');
  const b64 = 'ChunkData'.repeat(300);
  const frames = buildScreenFrames(session, 11, b64, 800, 450);
  const r = createReassembler(1000);
  for (const f of frames.slice(1).reverse()) {
    assert.equal(r.push(f, 100), null);
  }
  const done = r.push(frames[0], 100);
  assert.equal(done.id, 11);
  assert.equal(done.b64, b64);
  assert.equal(done.width, 800);
  assert.equal(done.height, 450);
  assert.equal(done.chunks, frames.length);
  assert.equal(r.size, 0);

  // Incomplete frame gets swept after its age cap.
  r.push(frames[0], 100);
  assert.equal(r.size, 1);
  r.sweep(1200);
  assert.equal(r.size, 0);

  // A frame that claims an absurd chunk count is ignored, not allocated.
  assert.equal(r.push({ t: 'scr', fr: 12, i: 0, n: 999, d: 'x' }, 100), null);
  // Total assembled length is capped even when each chunk looks valid.
  const huge = createReassembler();
  const fake = Array.from({ length: 160 }, (_, i) => ({
    t: 'scr',
    fr: 13,
    i,
    n: 160,
    d: 'x'.repeat(CHUNK_SIZE),
    ...(i === 0 ? { w: 1, h: 1 } : {}),
  }));
  for (const f of fake) huge.push(f, 100);
  assert.equal(huge.size, 0, 'over-cap frame must be discarded');
});

test('presets, pointer math, wheel clamp and stale-peer rule are bounded', () => {
  assert.deepEqual(screenPreset('low'), { width: 800, quality: 35 });
  assert.deepEqual(screenPreset('high'), { width: 1280, quality: 55 });
  assert.deepEqual(screenPreset('nope'), { width: 960, quality: 45 });
  assert.deepEqual(normalizePointer(150, 50, { left: 100, top: 0, width: 200, height: 100 }), {
    x: 0.25,
    y: 0.5,
  });
  assert.deepEqual(normalizePointer(1, 1, { left: 0, top: 0, width: 0, height: 0 }), {
    x: 0.5,
    y: 0.5,
  });
  assert.equal(clampWheel(-300), 3);
  assert.equal(clampWheel(90), -1);
  assert.equal(clampWheel(9999), -3);
  assert.equal(peerIsStale({ at: 0 }, 12000), true);
  assert.equal(peerIsStale({ at: 9000 }, 12000), false);
  assert.equal(peerIsStale(null, 100), true);
});