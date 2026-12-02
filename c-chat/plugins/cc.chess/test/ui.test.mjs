// 视图的冒烟测试：没有真宿主，就用 jsdom 当窗口、当桥。
//
// 覆盖的是「能不能真的下一盘」这条线：初始化 → 落座 → 三步落子 → 收到对手
// 的帧 → 认输结算；顺带确认存储与房间请求确实发给了宿主。
//
// 运行：node --test plugins/cc.chess/test/
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { JSDOM } from 'jsdom';

const HTML = new URL('../dist/index.html', import.meta.url);

/** 把视图装进一个 jsdom 窗口，并接管 window.parent 这一侧。 */
async function mount() {
  const dom = new JSDOM(await readFile(HTML, 'utf8'), { url: 'http://ccasset.localhost/cc.chess/dist/index.html' });
  const { window } = dom;

  const storage = new Map();
  const outgoing = [];
  const frames = [];
  const chats = [];

  const replyType = (type) =>
    ({
      'cc:storage.get': 'cc:storage.result',
      'cc:storage.set': 'cc:storage.result',
      'cc:storage.delete': 'cc:storage.result',
      'cc:storage.keys': 'cc:storage.result',
      'cc:net.join': 'cc:net.result',
      'cc:net.leave': 'cc:net.result',
      'cc:net.send': 'cc:net.result',
      'cc:chat.send': 'cc:chat.result',
      'cc:clipboard.set': 'cc:clipboard.result',
    })[type];

  const host = {
    postMessage(msg) {
      outgoing.push(msg);
      const type = replyType(msg.type);
      if (!type) return;
      const body = (() => {
        switch (msg.type) {
          case 'cc:storage.get':
            return { ok: true, value: storage.get(msg.key) ?? null };
          case 'cc:storage.set':
            storage.set(msg.key, msg.value);
            return { ok: true };
          case 'cc:storage.delete':
            return { ok: true, existed: storage.delete(msg.key) };
          case 'cc:storage.keys':
            return { ok: true, keys: [...storage.keys()] };
          case 'cc:net.join':
          case 'cc:net.leave':
            return { ok: true };
          case 'cc:net.send':
            frames.push(JSON.parse(msg.payload));
            return { ok: true, reached: 1 };
          case 'cc:chat.send':
            chats.push(msg.text);
            return { ok: true, id: 'm1' };
          default:
            return { ok: false, error: 'denied' };
        }
      })();
      window.setTimeout(() => window.postMessage({ type, rid: msg.rid, ...body }, '*'), 0);
    },
  };
  Object.defineProperty(window, 'parent', { value: host, configurable: true });
  // 心跳不是这里要测的东西：别让 20s 的定时器把测试进程拖住
  window.setInterval = () => 0;

  // 视图脚本用到的浏览器全局
  global.window = window;
  global.document = window.document;
  Object.defineProperty(globalThis, 'navigator', { value: window.navigator, configurable: true });
  global.HTMLElement = window.HTMLElement;

  await import('../dist/app.js?smoke=' + Math.random());

  const init = {
    type: 'cc:init',
    bridge: 1,
    extensionId: 'cc.chess',
    viewId: 'board',
    locale: 'zh-CN',
    rooms: ['chess'],
    services: ['storage', 'realtime', 'chat'],
    container: 'canvas',
    chatId: 'group-1',
    chatType: 'group',
    chatName: '周末棋友群',
  };
  window.postMessage(init, '*');
  await settle(window);

  const click = (sq) => {
    const btn = window.document.querySelector(`.sq[data-sq="${sq}"]`);
    assert.ok(btn, `square ${sq} missing`);
    btn.click();
  };

  return { dom, window, storage, frames, chats, outgoing, click };
}

const settle = (window, ms = 80) => new Promise((r) => window.setTimeout(r, ms));

const SQ = (name) => {
  const files = 'abcdefgh';
  const c = files.indexOf(name[0]);
  const r = 8 - Number(name[1]);
  return r * 8 + c;
};

/** 让对手从房间那头送来一帧 */
function inbound(window, payload, from = 'peer-1') {
  window.postMessage(
    { type: 'cc:net.event', room: 'chess', from, payload: JSON.stringify(payload), at: '' },
    '*',
  );
}

test('view boots, seats a player and plays a move in three taps', async (t) => {
  const { dom, window, frames, click } = await mount();
  t.after(() => dom.window.close());

  assert.equal(window.document.querySelectorAll('.sq').length, 64);
  assert.equal(window.document.getElementById('app').hidden, false);
  assert.match(window.document.getElementById('phase').textContent, /白方走棋/);

  // 落座
  window.document.getElementById('claim-w').click();
  await settle(window);
  assert.ok(frames.some((f) => f.type === 'claim' && f.side === 'w'));

  // 第一步：点 e2 兵 —— 两个落点被点亮
  click(SQ('e2'));
  let targets = window.document.querySelectorAll('.sq.target').length;
  assert.equal(targets, 2);

  // 第二步：点 e4 —— 只是预演，棋还没走
  click(SQ('e4'));
  assert.match(window.document.getElementById('hintline').textContent, /再点一次 e4/);
  assert.equal(window.document.querySelectorAll('.sq.target').length, 2);
  assert.equal(window.document.querySelectorAll('#moves .san').length, 0);

  // 第三步：再点 e4 —— 这步才算走
  click(SQ('e4'));
  await settle(window);
  const sans = [...window.document.querySelectorAll('#moves .san')].map((n) => n.textContent);
  assert.deepEqual(sans.filter(Boolean), ['e4']);
  assert.ok(frames.some((f) => f.type === 'moves' && f.moves.join() === 'e2e4'));
});

test('an incoming move list replays on the other side and the opponent move is accepted', async (t) => {
  const { dom, window, click, frames } = await mount();
  t.after(() => dom.window.close());
  window.document.getElementById('claim-b').click();
  await settle(window);

  inbound(window, { v: 1, type: 'moves', game: 'group-1', by: '林', moves: ['e2e4'] });
  await settle(window);
  assert.deepEqual(
    [...window.document.querySelectorAll('#moves .san')].map((n) => n.textContent).filter(Boolean),
    ['e4'],
  );

  // 黑方此时可以走 e5
  click(SQ('e7'));
  click(SQ('e5'));
  click(SQ('e5'));
  await settle(window);
  const last = frames.filter((f) => f.type === 'moves').at(-1);
  assert.deepEqual(last.moves, ['e2e4', 'e7e5']);
});

test('a shorter or diverging move list is refused instead of corrupting the board', async (t) => {
  const { dom, window } = await mount();
  t.after(() => dom.window.close());
  inbound(window, { v: 1, type: 'moves', game: 'group-1', moves: ['e2e4', 'e7e5'] });
  await settle(window);
  inbound(window, { v: 1, type: 'moves', game: 'group-1', moves: ['d2d4'] });
  await settle(window);
  const sans = [...window.document.querySelectorAll('#moves .san')].map((n) => n.textContent).filter(Boolean);
  assert.deepEqual(sans, ['e4', 'e5']);
});

test('guidance is readable only by the side it was addressed to', async (t) => {
  const { dom, window } = await mount();
  t.after(() => dom.window.close());
  window.document.getElementById('claim-w').click();
  await settle(window);

  inbound(window, {
    v: 1,
    type: 'hint',
    game: 'group-1',
    by: '阿岚',
    to: 'w',
    text: '先出马压住他',
    marks: ['f3'],
  });
  await settle(window);

  const mine = window.document.querySelector('#hints li');
  assert.match(mine.textContent, /先出马压住他/);
  assert.equal(mine.classList.contains('masked'), false);
});

test('guidance addressed to the other side is masked, and resigning ends the game', async (t) => {
  const { dom, window, chats } = await mount();
  t.after(() => dom.window.close());
  window.document.getElementById('claim-b').click();
  await settle(window);

  // 白方先走一步，轮到黑方，黑方才有认输按钮
  inbound(window, { v: 1, type: 'moves', game: 'group-1', by: '林', moves: ['e2e4'] });
  await settle(window);

  inbound(window, { v: 1, type: 'hint', game: 'group-1', by: '阿岚', to: 'w', text: '先出马压住他' });
  await settle(window);
  const li = window.document.querySelector('#hints li');
  assert.equal(li.classList.contains('masked'), true);
  assert.doesNotMatch(li.textContent, /先出马/);

  window.document.getElementById('resign').click();
  await settle(window);
  assert.match(window.document.getElementById('result').textContent, /白方胜/);
  assert.ok(chats.some((t) => t.includes('白方胜')));
});
