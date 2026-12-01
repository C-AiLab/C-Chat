#!/usr/bin/env node
/* Mock C-Chat host for in-browser smoke tests of cc.game.demo (.ccext takeover).
 *
 * Faithfully mirrors src-tauri/src/plugins/bridge.rs semantics:
 *   - identity via ?as=a|b on the page URL -> ccsid cookie -> session
 *   - ops: ctx friends friend_add friend_respond friend_remove
 *          store_get store_set send frame events
 *   - op-level errors: HTTP 200 {"ok":false,"error":...}; takeover/permission
 *     failures: HTTP 403 (page bridge treats 403 as bridge-dead)
 *   - friend_add rate limit 10/min per ext (same as friend_add_take_ticket)
 *   - first accept returns safety_code (first_accept_safety_code semantics)
 *   - send: manifest message_types gate + friend gate -> plugin_message event
 *   - frame: ephemeral-only gate + friend gate -> frame event (no persistence)
 *   - events: long poll, 20s cap, monotonic cursor
 *   - peer_status broadcast on session up/down (friends only)
 * Static: serves plugins/cc-game-demo/dist/ under Host ccext.localhost.
 */
'use strict';
const http = require('http');
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const PORT = 4319;
const DIST = '/home/z/my-project/c-chat/plugins/cc-game-demo/dist';
const EXT_ID = 'cc.game.demo';
const HOST_VERSION = '0.9.0';

// Manifest-declared message types (mirrors plugin.json; gates send/frame).
const MANIFEST_TYPES = new Set([
  'cc.game.demo/squad-invite',
  'cc.game.demo/chat',
  'cc.game.demo/frame',
]);
const EPHEMERAL_TYPES = new Set(['cc.game.demo/frame']);

const USERS = {
  a: { peer_id: 'a'.repeat(64), username: '张三' },
  b: { peer_id: 'b'.repeat(64), username: '李四' },
};

// ---- state ----
const sessions = {}; // sid -> {peer_id, username, kv:Map, queue:[], cursor, waiters:[], lastPoll, up}
const friends = {};  // "peerA|peerB" sorted -> {a: peerA, b: peerB}  (accepted)
const requests = {}; // "from|to" -> {from, to} (outgoing pending)
const addTickets = {}; // ext -> {window_start, count}
let cursorSeq = 0;

function sidOf(req, url) {
  const as = url.searchParams.get('as');
  if (as && USERS[as]) return as;
  const ck = /(?:^|;\s*)ccsid=([ab])(?:;|$)/.exec(req.headers.cookie || '');
  if (ck && USERS[ck[1]]) return ck[1];
  return null;
}
function ensureSession(sid) {
  if (sid && !sessions[sid]) {
    const u = USERS[sid];
    sessions[sid] = { ...u, kv: new Map(), queue: [], waiters: [], cursor: 0, up: false, lastSeen: Date.now() };
    console.log('session up:', sid, u.username);
  }
  return sid ? sessions[sid] : null;
}
function session(peerId) { return Object.values(sessions).find(s => s.peer_id === peerId); }
function sortedPair(a, b) { return [a, b].sort().join('|'); }
function isFriend(a, b) { return !!friends[sortedPair(a, b)]; }

function pushEvent(targetPeer, ev) {
  const s = session(targetPeer);
  if (!s) return; // not live — fire-and-forget frames are dropped (host parity)
  s.queue.push({ cursor: ++cursorSeq, e: ev });
  const ws = s.waiters.splice(0);
  for (const w of ws) w();
}

function takeTicket(ext) {
  const now = Date.now();
  const t = (addTickets[ext] ||= { start: now, n: 0 });
  if (now - t.start > 60_000) { t.start = now; t.n = 0; }
  t.n += 1;
  return t.n <= 10;
}

function friendRowsFor(me) {
  const accepted = [];
  const incoming = [];
  const outgoing = [];
  for (const f of Object.values(friends)) {
    if (f.a === me || f.b === me) {
      const other = f.a === me ? f.b : f.a;
      const os = session(other);
      accepted.push({ peer_id: other, username: nameOf(other), online: !!os });
    }
  }
  for (const r of Object.values(requests)) {
    if (r.to === me) incoming.push({ peer_id: r.from, username: nameOf(r.from), online: !!session(r.from) });
    if (r.from === me) outgoing.push({ peer_id: r.to, username: nameOf(r.to), online: !!session(r.to) });
  }
  return { friends: accepted, incoming, outgoing };
}
function nameOf(peer) {
  for (const s of Object.values(sessions)) if (s.peer_id === peer) return s.username;
  for (const [k, u] of Object.entries(USERS)) if (u.peer_id === peer) return u.username;
  return peer.slice(0, 8);
}

// safety code: same peer-pair accepts it exactly once (first_accept_safety_code parity)
const acceptedPairs = new Set();

const MIME = {
  '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css', '.json': 'application/json', '.png': 'image/png',
  '.svg': 'image/svg+xml', '.woff2': 'font/woff2',
};

let takeoverLive = true; // false => all __cc ops answer 403 (takeover handed back)
const activePolls = new Set(); // live /events responses — takeoff kicks them to 403

const server = http.createServer((req, res) => {
  const url = new URL(req.url, `http://ccext.localhost:${PORT}`);
  const segs = url.pathname.split('/').filter(Boolean);
  // ---- debug inject: simulate the C-Chat chat card button (on-action path) ----
  // POST /__cc_debug/action {to:'a'|'b', action:{...}} -> push_action_event parity
  if (segs[0] === '__cc_debug' && segs[1] === 'action') {
    let body = '';
    req.on('data', c => { body += c; });
    req.on('end', () => {
      const j = JSON.parse(body || '{}');
      const u = USERS[j.to];
      if (!u) { res.writeHead(404); return res.end('{"ok":false}'); }
      ensureSession(j.to);
      pushEvent(u.peer_id, { kind: 'action', action: j.action || {} });
      console.log('[inject]', j.to, JSON.stringify(j.action).slice(0, 160));
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end('{"ok":true}');
    });
    return;
  }
  if (segs[0] === '__cc_debug' && segs[1] === 'takeoff') {
    takeoverLive = false;
    // hand-back must wake every hung long-poll immediately (host parity:
    // the queues are dropped on hand-back, rx.changed() fires, polls return)
    for (const r of activePolls) {
      try {
        if (!r.writableEnded) {
          r.writeHead(403, { 'Content-Type': 'application/json' });
          r.end(JSON.stringify({ ok: false, error: 'no active takeover for this extension' }));
        }
      } catch (e) { }
    }
    activePolls.clear();
    console.log('[takeoff] bridge now answers 403 for everyone');
    res.writeHead(200, { 'Content-Type': 'application/json' });
    return res.end('{"ok":true}');
  }
  if (segs[0] === '__cc_debug' && segs[1] === 'takeon') {
    takeoverLive = true;
    console.log('[takeon] bridge live again');
    res.writeHead(200, { 'Content-Type': 'application/json' });
    return res.end('{"ok":true}');
  }
  // ---- bridge: /<ext_id>/__cc/<op> (parse_bridge_path parity) ----
  if (segs.length === 3 && segs[1] === '__cc') {
    if (!takeoverLive) {
      res.writeHead(403, { 'Content-Type': 'application/json' });
      return res.end(JSON.stringify({ ok: false, error: 'no active takeover for this extension' }));
    }
    const [urlExt, , op] = segs;
    if (urlExt !== EXT_ID || /[%]/.test(urlExt) || !/^[a-z0-9_.:-]+$/.test(urlExt)) {
      res.writeHead(403, { 'Content-Type': 'application/json' });
      return res.end(JSON.stringify({ ok: false, error: 'no active takeover for this extension' }));
    }
    let body = '';
    req.on('data', c => { body += c; if (body.length > 262144) req.destroy(); });
    req.on('end', () => {
      let j = {};
      try { j = body ? JSON.parse(body) : {}; } catch (e) {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        return res.end(JSON.stringify({ ok: false, error: 'invalid json body' }));
      }
      handleBridge(req, res, op, j);
    });
    return;
  }
  // ---- static (takeover origin serves dist under /<ext_id>/) ----
  let rel = decodeURIComponent(url.pathname);
  if (rel === '/' || rel === '') rel = '/' + EXT_ID + '/index.html';
  // strip the ext-id segment so the URL shape matches the real ccext:// origin
  if (rel === '/' + EXT_ID) rel = '/' + EXT_ID + '/index.html';
  if (rel.startsWith('/' + EXT_ID + '/')) rel = rel.slice(EXT_ID.length + 2);
  else { res.writeHead(403); return res.end('forbidden'); }
  if (rel === '' || rel === '/') rel = 'index.html';
  const file = path.normalize(path.join(DIST, rel));
  if (!file.startsWith(DIST)) { res.writeHead(403); return res.end('forbidden'); }
  fs.readFile(file, (err, data) => {
    if (err) { res.writeHead(404); return res.end('not found'); }
    const hdrs = { 'Content-Type': MIME[path.extname(file)] || 'application/octet-stream' };
    // page fetch of __cc/op resolves against the directory (query is lost),
    // so identity MUST ride a cookie — pin it on the page load.
    const pageSid = sidOf(req, url);
    if (pageSid) hdrs['Set-Cookie'] = `ccsid=${pageSid}; Path=/; SameSite=Lax`;
    res.writeHead(200, hdrs);
    res.end(data);
  });
});

async function handleBridge(req, res, op, body) {
  const send = (code, obj) => {
    res.writeHead(code, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify(obj));
  };
  const opErr = e => send(200, { ok: false, error: e });
  const url = new URL(req.url, 'http://x');
  const sid = sidOf(req, url);
  if (!sid) return send(403, { ok: false, error: 'no active takeover for this extension' });
  const me = USERS[sid];
  const s = ensureSession(sid);
  s.lastSeen = Date.now();
  const log = (...a) => console.log(new Date().toISOString().slice(11, 23), `[${me.username}]`, op, ...a);
  log(JSON.stringify(body).slice(0, 200));

  switch (op) {
    case 'ctx': {
      return send(200, {
        ext_id: EXT_ID, peer_id: me.peer_id, username: me.username,
        host_version: HOST_VERSION, engine: 'cchat',
      });
    }
    case 'friends': {
      return send(200, { ok: true, ...friendRowsFor(me.peer_id) });
    }
    case 'friend_add': {
      const peer = String(body.peer_id || '').trim();
      if (!peer) return opErr('missing peer_id');
      if (!/^[0-9a-f]{8,}$/i.test(peer)) return opErr('invalid peer id');
      if (peer === me.peer_id) return opErr('cannot add self');
      if (!Object.values(USERS).some(u => u.peer_id === peer)) return opErr('peer not found');
      if (!takeTicket(EXT_ID)) return opErr('rate_limited');
      if (!isFriend(me.peer_id, peer)) requests[me.peer_id + '|' + peer] = { from: me.peer_id, to: peer };
      return send(200, { ok: true });
    }
    case 'friend_respond': {
      const peer = String(body.peer_id || '').trim();
      const accept = !!body.accept;
      const r = requests[peer + '|' + me.peer_id];
      if (accept) {
        if (!r) return opErr('request not found');
        delete requests[peer + '|' + me.peer_id];
        friends[sortedPair(me.peer_id, peer)] = { a: me.peer_id, b: peer };
        const resp = { ok: true, username: nameOf(peer) };
        const key = sortedPair(me.peer_id, peer);
        if (!acceptedPairs.has(key)) {
          acceptedPairs.add(key);
          resp.safety_code = [1, 2, 3, 4].map(() => crypto.randomInt(0, 9)).join('');
        }
        pushEvent(peer, { kind: 'plugin_message', chat_id: me.peer_id, peer_id: me.peer_id, content_type: 'plugin:cc.game.demo/chat', content: JSON.stringify({ card: { title: null, rows: [{ type: 'text', text: '我通过了你的好友申请' }] } }) });
        return send(200, resp);
      }
      delete requests[peer + '|' + me.peer_id];
      return send(200, { ok: true });
    }
    case 'friend_remove': {
      const peer = String(body.peer_id || '').trim();
      delete friends[sortedPair(me.peer_id, peer)];
      delete requests[me.peer_id + '|' + peer];
      delete requests[peer + '|' + me.peer_id];
      return send(200, { ok: true });
    }
    case 'store_get': {
      return send(200, { ok: true, value: s.kv.get(String(body.key || '')) ?? null });
    }
    case 'store_set': {
      s.kv.set(String(body.key || ''), String(body.value ?? ''));
      return send(200, { ok: true });
    }
    case 'send': {
      const chatId = String(body.chat_id || '');
      if (!chatId) return opErr('missing chat_id');
      if (!isFriend(me.peer_id, chatId)) return opErr('not_friend');
      let payload;
      try { payload = JSON.parse(String(body.payload || '')); } catch (e) { return opErr('invalid_payload'); }
      const type = String(payload.type || '');
      if (!MANIFEST_TYPES.has(type)) return opErr('unknown_type');
      if (EPHEMERAL_TYPES.has(type)) return opErr('use_frame_op');
      const id = 'msg_' + (++cursorSeq);
      pushEvent(chatId, {
        kind: 'plugin_message', chat_id: me.peer_id, peer_id: me.peer_id,
        content_type: 'plugin:' + type, content: JSON.stringify(payload.content || {}),
      });
      return send(200, { ok: true, message_id: id });
    }
    case 'frame': {
      const chatId = String(body.chat_id || '');
      if (!chatId) return opErr('missing chat_id');
      if (!isFriend(me.peer_id, chatId)) return opErr('not_friend');
      let payload;
      try { payload = JSON.parse(String(body.payload || '')); } catch (e) { return opErr('invalid_payload'); }
      const type = String(payload.type || '');
      if (!EPHEMERAL_TYPES.has(type)) return opErr('not_ephemeral');
      pushEvent(chatId, {
        kind: 'frame', peer_id: me.peer_id,
        content_type: 'plugin:' + type, content: JSON.stringify(payload.content || {}),
      });
      return send(200, { ok: true, queued: 1 });
    }
    case 'events': {
      const since = Number(body.since || 0) || 0;
      const drain = () => {
        const out = s.queue.filter(x => x.cursor > since);
        return { cursor: out.length ? out[out.length - 1].cursor : since, events: out.map(x => x.e) };
      };
      const first = drain();
      if (first.events.length || s.pollNow) return send(200, { ok: true, ...first });
      s.pollNow = true;
      // first poll of a fresh page: mark up + notify friends
      if (!s.up) {
        s.up = true;
        for (const f of friendRowsFor(me.peer_id).friends) {
          pushEvent(f.peer_id, { kind: 'peer_status', peer_id: me.peer_id, online: true });
        }
      }
      // 20s cap like the host; deliver as soon as anything arrives
      const t = setTimeout(() => { s.waiters.splice(s.waiters.indexOf(wake) >>> 0, 1); finish(); }, 20_000);
      const wake = () => { clearTimeout(t); finish(); };
      s.waiters.push(wake);
      let done = false;
      const finish = () => {
        if (done) return; done = true;
        s.pollNow = false;
        activePolls.delete(res);
        if (res.writableEnded) return; // already kicked to 403 by takeoff
        send(200, { ok: true, ...drain() });
      };
      activePolls.add(res);
      return;
    }
    default:
      return send(404, { ok: false, error: 'unknown op' });
  }
}

server.on('connection', sock => {
  sock.on('close', () => { /* sessions persist; down-detect via GC below */ });
});

// session lifecycle: a session with no poller for >25s is considered gone
setInterval(() => {
  const now = Date.now();
  for (const [sid, s] of Object.entries(sessions)) {
    if (s.up && !s.pollNow && now - (s.lastSeen || 0) > 25_000) {
      s.up = false;
      console.log('session down:', sid, s.username);
      for (const f of friendRowsFor(s.peer_id).friends) {
        pushEvent(f.peer_id, { kind: 'peer_status', peer_id: s.peer_id, online: false });
      }
    }
  }
}, 5_000);

server.listen(PORT, '127.0.0.1', () => {
  console.log(`mock cc host on http://ccext.localhost:${PORT} (dist: ${DIST})`);
  console.log('  page A: http://ccext.localhost:4319/cc.game.demo/?as=a   (张三)');
  console.log('  page B: http://ccext.localhost:4319/cc.game.demo/?as=b   (李四)');
});
// session bootstrap for any request that carries a sid (cookie or ?as=)
server.on('request', req => {
  try { ensureSession(sidOf(req, new URL(req.url, 'http://x'))); } catch (e) { }
});
