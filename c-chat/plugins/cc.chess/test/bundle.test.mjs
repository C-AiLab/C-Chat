// 交付物本身的测试：跑的是打包后的 dist/index.html（内联脚本），不是源文件。
// 源文件测试保证逻辑对，这一份保证「装到别人机器上的那个文件」能起来。
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { JSDOM } from 'jsdom';

const ENTRY = new URL('../dist/index.html', import.meta.url);

test('the packaged view boots, plays and syncs from the inline script', async (t) => {
  const html = await readFile(ENTRY, 'utf8');
  const storage = new Map();
  const frames = [];

  const host = {
    postMessage(msg) {
      const reply = (body) =>
        window.setTimeout(() => window.postMessage({ type: `cc:${msg.type.split(':')[1].split('.')[0]}.result`, rid: msg.rid, ...body }, '*'), 0);
      switch (msg.type) {
        case 'cc:storage.get':
          return reply({ ok: true, value: storage.get(msg.key) ?? null });
        case 'cc:storage.set':
          storage.set(msg.key, msg.value);
          return reply({ ok: true });
        case 'cc:net.join':
          return reply({ ok: true });
        case 'cc:net.send':
          frames.push(JSON.parse(msg.payload));
          return reply({ ok: true, reached: 1 });
        case 'cc:chat.send':
          return reply({ ok: true, id: 'm1' });
        default:
          return reply({ ok: false, error: 'denied' });
      }
    },
  };

  let window;
  const dom = new JSDOM(html, {
    url: 'http://ccasset.localhost/cc.chess/dist/index.html',
    runScripts: 'dangerously',
    resources: undefined,
    beforeParse(win) {
      window = win;
      window.setInterval = () => 0;
      Object.defineProperty(win, 'parent', { value: host, configurable: true });
    },
  });
  t.after(() => dom.window.close());

  const tick = (ms = 60) => new Promise((r) => window.setTimeout(r, ms));
  await tick();

  window.postMessage(
    {
      type: 'cc:init',
      bridge: 1,
      extensionId: 'cc.chess',
      viewId: 'board',
      locale: 'zh-CN',
      rooms: ['chess'],
      services: ['storage', 'realtime', 'chat'],
      chatId: 'group-1',
      chatType: 'group',
      chatName: '周末棋友群',
    },
    '*',
  );
  await tick();

  const doc = window.document;
  assert.equal(doc.querySelectorAll('.sq').length, 64);
  assert.equal(doc.getElementById('app').hidden, false);

  doc.getElementById('claim-w').click();
  await tick();
  assert.ok(frames.some((f) => f.type === 'claim' && f.side === 'w'));

  const at = (name) => {
    const c = 'abcdefgh'.indexOf(name[0]);
    const r = 8 - Number(name[1]);
    return doc.querySelector(`.sq[data-sq="${r * 8 + c}"]`);
  };
  at('e2').click();
  at('e4').click();
  assert.equal(doc.querySelectorAll('#moves .san').length, 0, 'the preview must not move a piece');
  at('e4').click();
  await tick();

  const sans = [...doc.querySelectorAll('#moves .san')].map((n) => n.textContent).filter(Boolean);
  assert.deepEqual(sans, ['e4']);
  assert.ok(frames.some((f) => f.type === 'moves' && f.moves.join() === 'e2e4'));
});
