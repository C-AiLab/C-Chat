// Packaged view smoke test: runs the inline-script dist/index.html inside JSDOM
// with a fake host bridge, covering host start + invite, guest join + screen
// reassembly + control request + lease + input frame.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { JSDOM } from 'jsdom';

const HTML = new URL('../dist/index.html', import.meta.url);

function makeHost(window, overrides = {}) {
  const sent = [];
  const storage = new Map();
  const chats = [];
  const netFrames = [];
  const desktopCalls = [];
  const reply = (msg, body) => {
    const ns = msg.type.split(':')[1].split('.')[0];
    window.setTimeout(
      () => window.postMessage({ type: `cc:${ns}.result`, rid: msg.rid, ...body }, '*'),
      0,
    );
  };
  const host = {
    postMessage(msg) {
      sent.push(msg);
      switch (msg.type) {
        case 'cc:net.join':
        case 'cc:net.leave':
          return reply(msg, { ok: true });
        case 'cc:net.send':
          netFrames.push(JSON.parse(msg.payload));
          return reply(msg, { ok: true, reached: 1 });
        case 'cc:storage.get':
          return reply(msg, { ok: true, value: storage.get(msg.key) ?? null });
        case 'cc:storage.set':
          storage.set(msg.key, msg.value);
          return reply(msg, { ok: true });
        case 'cc:chat.send':
          chats.push(msg.text);
          return reply(msg, { ok: true, id: chats.length });
        case 'cc:messages.read':
          return reply(msg, {
            ok: true,
            messages: [
              { from: 'AI 助手', text: '我看到你共享的终端了，先看报错第 3 行。', mine: false },
              { from: '我', text: '好，正在改。', mine: true },
            ],
          });
        case 'cc:clipboard.set':
          return reply(msg, { ok: true, chars: msg.text.length });
        case 'cc:notify':
          return reply(msg, { ok: true });
        case 'cc:desktop.share':
          desktopCalls.push({ type: 'share', on: msg.on });
          return reply(msg, {
            ok: true,
            status: { active: true, expires_in: 1800, controller: null, supported: true },
          });
        case 'cc:desktop.capture':
          desktopCalls.push({ type: 'capture' });
          return reply(msg, {
            ok: true,
            jpeg_base64: 'BBBB'.repeat(700),
            width: 960,
            height: 540,
            bytes: 2800,
            at: 1,
          });
        case 'cc:desktop.status':
          return reply(msg, {
            ok: true,
            status: { active: true, expires_in: 1700, controller: null, supported: true },
          });
        case 'cc:desktop.stop':
          desktopCalls.push({ type: 'stop' });
          return reply(msg, {
            ok: true,
            status: { active: false, expires_in: 0, controller: null, supported: true },
          });
        case 'cc:desktop.grant':
          desktopCalls.push({ type: 'grant', peer: msg.peer, label: msg.label });
          return reply(msg, {
            ok: true,
            lease: { token: 'tok-1', peer: msg.peer, label: msg.label, expires_in: 120 },
          });
        case 'cc:desktop.revoke':
          desktopCalls.push({ type: 'revoke' });
          return reply(msg, {
            ok: true,
            status: { active: true, expires_in: 1600, controller: null, supported: true },
          });
        case 'cc:desktop.input':
          desktopCalls.push({ type: 'input', token: msg.token, events: msg.events });
          return reply(msg, { ok: true, accepted: msg.events.length, lease_expires_in: 110 });
        default:
          return overrides[msg.type] ? overrides[msg.type](msg, reply) : reply(msg, { ok: false, error: 'denied' });
      }
    },
  };
  return { host, sent, netFrames, chats, desktopCalls, storage };
}

async function mount(services, overrides, initExtra = {}) {
  const html = await readFile(HTML, 'utf8');
  let window;
  const harness = { sent: [], netFrames: [], chats: [], desktopCalls: [] };
  const hostHolder = {};
  const dom = new JSDOM(html, {
    url: 'http://ccasset.localhost/cc.collab/dist/index.html',
    runScripts: 'dangerously',
    beforeParse(win) {
      window = win;
      win.setInterval = () => 0; // don't let heartbeats keep node alive
      Object.defineProperty(win, 'parent', {
        value: { postMessage: (msg) => hostHolder.real.postMessage(msg) },
        configurable: true,
      });
    },
  });
  const built = makeHost(window, overrides);
  hostHolder.real = built.host;
  Object.assign(harness, built);
  const tick = (ms = 40) => new Promise((r) => window.setTimeout(r, ms));
  await tick();
  window.postMessage(
    {
      type: 'cc:init',
      bridge: 1,
      extensionId: 'cc.collab',
      viewId: 'collab',
      locale: 'zh-CN',
      rooms: ['collab'],
      services,
      host: { closeToTray: false },
      theme: null,
      ...initExtra,
    },
    '*',
  );
  await tick(100);
  return { dom, window, tick, ...harness };
}

test('host starts sharing, shows invite code and posts the invite to chat', async () => {
  const t = await mount(
    ['storage', 'realtime', 'chat', 'messages', 'notify', 'clipboard', 'screen', 'input'],
    {},
    { chatId: 'g1', chatType: 'group', chatName: '开发群' },
  );
  const doc = t.window.document;
  assert.equal(doc.getElementById('boot').hidden, true);
  assert.equal(doc.getElementById('app').hidden, false);
  assert.match(doc.getElementById('msgs').textContent, /AI 助手/);

  doc.getElementById('startBtn').click();
  await t.tick(160);
  assert.ok(t.desktopCalls.some((c) => c.type === 'share' && c.on === true));
  assert.equal(doc.getElementById('inviteCard').hidden, false);
  const code = doc.getElementById('inviteCode').textContent;
  assert.match(code, /^[A-Z2-9]{4}-[A-Z2-9]{4}-[A-Z2-9]{4}$/);
  assert.ok(t.chats.some((c) => c.includes(code)), 'invite should be posted to the current chat');
  assert.equal(doc.getElementById('badge').textContent, '本机共享中');

  doc.getElementById('copyInvite').click();
  await t.tick(60);
  assert.ok(t.sent.some((m) => m.type === 'cc:clipboard.set' && m.text.includes(code)));

  doc.getElementById('stopHost').click();
  await t.tick(120);
  assert.ok(t.desktopCalls.some((c) => c.type === 'stop'));
  assert.ok(t.netFrames.some((f) => f.t === 'end'));
  t.dom.window.close();
});

test('guest joins with a code, reassembles the screen and sends control input under a lease', async () => {
  const t = await mount(
    ['storage', 'realtime', 'chat', 'messages', 'notify', 'clipboard', 'screen', 'input'],
    {},
    { chatId: 'g1', chatType: 'group' },
  );
  const doc = t.window.document;
  doc.getElementById('joinCode').value = 'ABCD-EFGH-JKLM';
  doc.getElementById('joinBtn').click();
  await t.tick(160);
  const join = t.netFrames.find((f) => f.t === 'join');
  assert.ok(join, 'guest should announce join');
  assert.equal(join.sid.startsWith('c'), true);

  // Host presence + a two-chunk screen frame stamped with the same sid/tag.
  const sess = { sid: join.sid, tag: join.tag };
  t.window.postMessage(
    {
      type: 'cc:net.event',
      room: 'collab',
      from: 'host-peer',
      payload: JSON.stringify({ t: 'presence', ...sess, host: '主机', peers: ['访客AB'] }),
    },
    '*',
  );
  await t.tick(20);
  const b64 = 'QUFB'.repeat(400);
  const mid = 1350;
  t.window.postMessage(
    {
      type: 'cc:net.event',
      room: 'collab',
      from: 'host-peer',
      payload: JSON.stringify({ t: 'scr', ...sess, fr: 1, i: 0, n: 3, w: 960, h: 540, d: b64.slice(0, mid) }),
    },
    '*',
  );
  t.window.postMessage(
    {
      type: 'cc:net.event',
      room: 'collab',
      from: 'host-peer',
      payload: JSON.stringify({ t: 'scr', ...sess, fr: 1, i: 1, n: 3, d: b64.slice(mid, mid * 2) }),
    },
    '*',
  );
  t.window.postMessage(
    {
      type: 'cc:net.event',
      room: 'collab',
      from: 'host-peer',
      payload: JSON.stringify({ t: 'scr', ...sess, fr: 1, i: 2, n: 3, d: b64.slice(mid * 2) }),
    },
    '*',
  );
  await t.tick(100);
  const img = doc.getElementById('screenImg');
  assert.equal(img.hidden, false);
  assert.equal(img.src.startsWith('data:image/jpeg;base64,'), true);
  assert.equal(doc.getElementById('controlBar').hidden, true);

  doc.getElementById('requestControl').click();
  await t.tick(100);
  const req = t.netFrames.find((f) => f.t === 'req');
  assert.ok(req && req.req);
  t.window.postMessage(
    {
      type: 'cc:net.event',
      room: 'collab',
      from: 'host-peer',
      payload: JSON.stringify({ t: 'lease', ...sess, req: req.req, token: 'tok-g', expires_in: 120, label: '访客' }),
    },
    '*',
  );
  await t.tick(80);
  assert.equal(doc.getElementById('controlBar').hidden, false);
  assert.match(doc.getElementById('controlText').textContent, /你正在控制主机/);

  // Clicking the stage queues an input frame carrying the lease token.
  doc.getElementById('stage').dispatchEvent(new t.window.MouseEvent('click', { bubbles: true, clientX: 100, clientY: 100 }));
  await t.tick(160);
  const input = t.netFrames.find((f) => f.t === 'input');
  assert.ok(input, 'control click should emit an input frame');
  assert.equal(input.token, 'tok-g');
  assert.ok(input.events.some((e) => e.t === 'click'));
  t.dom.window.close();
});

test('host forwards a valid lease input batch to the host desktop door and shows requests', async () => {
  const t = await mount(
    ['storage', 'realtime', 'chat', 'messages', 'notify', 'clipboard', 'screen', 'input'],
    {},
    { chatId: 'g1', chatType: 'group' },
  );
  const doc = t.window.document;
  doc.getElementById('startBtn').click();
  await t.tick(160);
  const code = doc.getElementById('inviteCode').textContent.replace(/-/g, '');
  const sess = { sid: doc.getElementById('inviteCode').textContent, tag: '' };
  // Derive session from the code via the same page helper indirectly: read outbound presence frame.
  const presence = t.netFrames.find((f) => f.t === 'presence');
  assert.ok(presence, 'host should announce presence');
  const s = { sid: presence.sid, tag: presence.tag };

  t.window.postMessage(
    {
      type: 'cc:net.event',
      room: 'collab',
      from: 'guest-peer',
      payload: JSON.stringify({ t: 'req', ...s, req: 'rq-1', name: '小明' }),
    },
    '*',
  );
  await t.tick(100);
  assert.match(doc.getElementById('pendingList').textContent, /小明/);

  // Click allow; host confirmation is mocked as accepted.
  const allowBtn = doc.querySelector('#pendingList button');
  assert.ok(allowBtn);
  allowBtn.click();
  await t.tick(180);
  assert.ok(t.desktopCalls.some((c) => c.type === 'grant' && c.peer === 'guest-peer'));
  const lease = t.netFrames.find((f) => f.t === 'lease');
  assert.ok(lease && lease.token === 'tok-1' && lease.req === 'rq-1');
  assert.match(doc.getElementById('leaseRow').textContent, /小明/);

  // A forged token is ignored; the live token is forwarded.
  t.window.postMessage(
    {
      type: 'cc:net.event',
      room: 'collab',
      from: 'guest-peer',
      payload: JSON.stringify({ t: 'input', ...s, token: 'wrong', events: [{ t: 'move', x: 0.2, y: 0.2 }] }),
    },
    '*',
  );
  t.window.postMessage(
    {
      type: 'cc:net.event',
      room: 'collab',
      from: 'guest-peer',
      payload: JSON.stringify({ t: 'input', ...s, token: 'tok-1', events: [{ t: 'move', x: 0.2, y: 0.2 }] }),
    },
    '*',
  );
  await t.tick(120);
  const inputs = t.desktopCalls.filter((c) => c.type === 'input');
  assert.equal(inputs.length, 1);
  assert.equal(inputs[0].token, 'tok-1');

  doc.getElementById('revokeControl').click();
  await t.tick(80);
  assert.ok(t.desktopCalls.some((c) => c.type === 'revoke'));
  assert.ok(t.netFrames.some((f) => f.t === 'revoke'));
  assert.equal(code.length, 12);
  assert.equal(sess.tag, '');
  t.dom.window.close();
});