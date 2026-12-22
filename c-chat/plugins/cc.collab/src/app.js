// UI + bridge glue for cc.collab. Runs inside the opaque-origin iframe; talks
// to C-Chat only through parent.postMessage (see docs/BRIDGE.md 4.16.1).

const $ = (id) => document.getElementById(id);

let ridSeq = 1;
const waiting = new Map();

function call(type, payload = {}) {
  return new Promise((resolve, reject) => {
    const rid = ridSeq++;
    const slow = type === 'cc:desktop.share' || type === 'cc:desktop.grant';
    const timer = window.setTimeout(() => {
      if (waiting.delete(rid)) reject(new Error('宿主没有在限定时间内回应'));
    }, slow ? 150000 : type === 'cc:desktop.capture' ? 20000 : 12000);
    waiting.set(rid, { resolve, reject, timer });
    parent.postMessage({ type, rid, ...payload }, '*');
  });
}

function replyMessage(data) {
  if (!data || typeof data.type !== 'string' || !data.type.endsWith('.result')) return false;
  const entry = waiting.get(data.rid);
  if (!entry) return false;
  waiting.delete(data.rid);
  window.clearTimeout(entry.timer);
  entry.resolve(data);
  return true;
}

const S = {
  init: null,
  services: new Set(),
  rooms: new Set(),
  chatId: '',
  chatType: '',
  chatName: '',
  locale: 'zh-CN',
  role: 'idle', // idle | host | guest
  session: null,
  code: '',
  name: '访客',
  quality: 'medium',
  joinedRoom: false,
  peers: new Map(),
  pending: new Map(),
  hostLease: null,
  guestLease: null,
  myReq: null,
  hostSeen: 0,
  frameId: 0,
  currentFrame: 0,
  pendingShot: null,
  sendingShot: false,
  capturing: false,
  captureTimer: null,
  captureFailures: 0,
  sendTimes: [],
  timers: [],
  statusTimer: null,
  leaseTimer: null,
  reassembler: null,
  messages: [],
  lastNotifyAt: 0,
  busyGrant: false,
  inputQueue: [],
  inputTimer: null,
  lastMoveAt: 0,
  lastMovePos: null,
};

function friendlyErr(e) {
  const text = String((e && e.message) || e || '未知错误');
  if (/not granted|denied|permission/i.test(text)) return text + '（到 设置 → 扩展 → 协同开发 打开对应权限）';
  if (/no window|needs an answer/i.test(text)) return text + '（请把 C-Chat 窗口切到前台后再确认）';
  if (/not active/i.test(text)) return '共享已停止或已到期';
  return text;
}

let noticeTimer = null;
function note(text, kind = 'info') {
  const el = $('notice');
  if (!el) return;
  el.textContent = text;
  el.className = 'notice' + (kind === 'warn' ? ' warn' : kind === 'bad' ? ' bad' : '');
  el.hidden = false;
  window.clearTimeout(noticeTimer);
  noticeTimer = window.setTimeout(() => {
    el.hidden = true;
  }, kind === 'info' ? 4500 : 8000);
}

function hasService(name) {
  return S.services.has(name);
}

function cleanName(raw, fallback = '访客') {
  const s = String(raw ?? '').replace(/[\u0000-\u001f\u007f]/g, '').trim().slice(0, 24);
  return s || fallback;
}

function nowMs() {
  return Date.now();
}

function fmtTime(sec) {
  const s = Math.max(0, Math.floor(sec));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

function clearTimers() {
  for (const id of S.timers) window.clearInterval(id);
  S.timers = [];
  if (S.captureTimer) window.clearTimeout(S.captureTimer);
  S.captureTimer = null;
  if (S.statusTimer) window.clearInterval(S.statusTimer);
  S.statusTimer = null;
  if (S.leaseTimer) window.clearInterval(S.leaseTimer);
  S.leaseTimer = null;
  if (S.inputTimer) window.clearTimeout(S.inputTimer);
  S.inputTimer = null;
  S.inputQueue = [];
}

function addInterval(fn, ms) {
  const id = window.setInterval(fn, ms);
  S.timers.push(id);
  return id;
}

function resetStage() {
  $('screenImg').hidden = true;
  $('screenImg').removeAttribute('src');
  $('stageEmpty').hidden = false;
  $('stageWait').hidden = true;
  $('controlBar').hidden = true;
  $('stage').classList.remove('controlling');
  $('controlText').textContent = '';
  $('frameInfo').textContent = '';
  $('stageMeta').textContent = '';
  if (S.role === 'host') {
    $('stageTitle').textContent = '本机屏幕共享中';
    $('emptyTitle').textContent = '正在共享本机屏幕';
    $('emptyHint').textContent = '画面会实时发给已加入的访客；关闭此视图、点窗口顶部红条或到 30 分钟都会自动停止。';
  } else if (S.role === 'guest') {
    $('stageTitle').textContent = '等待主机画面';
    $('emptyTitle').textContent = '等待主机共享画面…';
    $('emptyHint').textContent = '已用邀请码加入；主机开始截屏后画面会出现在这里。';
  } else {
    $('stageTitle').textContent = '还没开始协作';
    $('emptyTitle').textContent = '发起共享，或输入邀请码加入';
    $('emptyHint').textContent = '共享屏幕最长 30 分钟；控制权每次 2 分钟且只能给一个人，随时可在窗口顶部收回。';
  }
}

function cleanupSession() {
  clearTimers();
  S.role = 'idle';
  S.session = null;
  S.code = '';
  S.peers.clear();
  S.pending.clear();
  S.hostLease = null;
  S.guestLease = null;
  S.myReq = null;
  S.hostSeen = 0;
  S.currentFrame = 0;
  S.pendingShot = null;
  S.sendingShot = false;
  S.capturing = false;
  S.captureFailures = 0;
  S.busyGrant = false;
  S.reassembler = null;
  S.lastMovePos = null;
  resetStage();
  render();
}

async function ensureJoined() {
  if (S.joinedRoom) return true;
  if (!hasService('realtime')) {
    throw new Error('未授权好友实时网络（access:network），去扩展设置允许后重试');
  }
  const r = await call('cc:net.join', { room: ROOM });
  if (!r.ok) throw new Error(r.error || '加入房间失败');
  S.joinedRoom = true;
  return true;
}

async function waitBudget() {
  for (let guard = 0; guard < 200; guard += 1) {
    const now = Date.now();
    S.sendTimes = S.sendTimes.filter((t) => now - t < 1000);
    if (S.sendTimes.length < 24) {
      S.sendTimes.push(now);
      return;
    }
    const wait = Math.max(5, 1000 - (now - S.sendTimes[0]) + 4);
    await new Promise((r) => window.setTimeout(r, wait));
  }
}

function utf8Bytes(text) {
  let bytes = 0;
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code < 0x80) bytes += 1;
    else if (code < 0x800) bytes += 2;
    else if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
      const next = text.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        i += 1;
      } else {
        bytes += 3;
      }
    } else bytes += 3;
  }
  return bytes;
}

async function sendFrame(obj) {
  let payload;
  try {
    payload = JSON.stringify(obj);
  } catch {
    return { ok: false, error: '无法序列化帧' };
  }
  if (utf8Bytes(payload) > 2048) {
    return { ok: false, error: '帧超过 2048 字节' };
  }
  await waitBudget();
  try {
    return await call('cc:net.send', { room: ROOM, payload });
  } catch (e) {
    return { ok: false, error: friendlyErr(e) };
  }
}

function broadcast(obj) {
  if (!S.session) return Promise.resolve({ ok: false });
  return sendFrame({ ...obj, sid: S.session.sid, tag: S.session.tag });
}

function notify(text) {
  if (!hasService('notify')) return;
  const now = Date.now();
  if (now - S.lastNotifyAt < 3500) return;
  S.lastNotifyAt = now;
  void call('cc:notify', { text }).catch(() => {});
}

// ---------------------------------------------------------------------------
// Chat / AI assistant side
// ---------------------------------------------------------------------------

function renderMessages() {
  const box = $('msgs');
  if (!box) return;
  box.textContent = '';
  if (!S.messages.length) {
    const empty = document.createElement('div');
    empty.className = 'empty-msgs';
    empty.textContent = hasService('messages')
      ? S.chatId
        ? '这个会话还没有文字消息。发一句介绍一下当前协作吧。'
        : '这个视图没有绑定会话，先把它开到群聊或 AI 助手会话里。'
      : '未授权读取会话消息（read:messages:text）';
    box.appendChild(empty);
    return;
  }
  for (const m of S.messages.slice(-20)) {
    const row = document.createElement('div');
    row.className = 'msg' + (m.mine ? ' mine' : '');
    const from = document.createElement('div');
    from.className = 'from';
    from.textContent = cleanName(m.from, m.mine ? '我' : '成员');
    const text = document.createElement('div');
    text.className = 'text';
    text.textContent = String(m.text ?? '');
    row.appendChild(from);
    row.appendChild(text);
    box.appendChild(row);
  }
  box.scrollTop = box.scrollHeight;
}

async function refreshMessages() {
  if (!hasService('messages') || !S.chatId) {
    renderMessages();
    return;
  }
  try {
    const r = await call('cc:messages.read', { limit: 20 });
    if (r.ok && Array.isArray(r.messages)) {
      S.messages = r.messages;
      renderMessages();
    }
  } catch {
    // Rate limit or transient: keep what we have.
  }
}

async function sendChat(text, quiet = false) {
  const clean = String(text ?? '').trim().slice(0, 500);
  if (!clean) return false;
  if (!hasService('chat')) {
    if (!quiet) note('未授权发消息（send:messages:text），去扩展设置允许后重试', 'warn');
    return false;
  }
  try {
    const r = await call('cc:chat.send', { text: clean });
    if (!r.ok) throw new Error(r.error || '发送失败');
    window.setTimeout(() => void refreshMessages(), 450);
    return true;
  } catch (e) {
    if (!quiet) note('发到会话失败：' + friendlyErr(e), 'warn');
    return false;
  }
}

// ---------------------------------------------------------------------------
// Host flow
// ---------------------------------------------------------------------------

function startHostTimers() {
  clearTimers();
  S.statusTimer = window.setInterval(() => void pollHostStatus(), 1500);
  S.timers.push(S.statusTimer);
  addInterval(() => {
    if (S.role !== 'host') return;
    prunePeers();
    broadcastPresence();
    render();
  }, 3000);
  addInterval(() => {
    if (S.role === 'host') renderControlPanel();
  }, 500);
  S.reassembler = createReassembler();
}

async function startHost() {
  if (S.role !== 'idle') return;
  if (!hasService('realtime')) return note('缺少好友实时网络权限（access:network）', 'bad');
  if (!hasService('screen')) {
    return note('缺少屏幕共享权限（screen:capture）：到 设置 → 扩展 → 协同开发 打开并启用插件', 'bad');
  }
  S.quality = $('startQuality').value || 'medium';
  savePrefs();
  $('startBtn').disabled = true;
  try {
    await ensureJoined();
    const share = await call('cc:desktop.share', { on: true });
    if (!share.ok) throw new Error(share.error || '共享未获允许');
  } catch (e) {
    $('startBtn').disabled = false;
    note('开始共享失败：' + friendlyErr(e), 'bad');
    return;
  }
  $('startBtn').disabled = false;
  const code = randomCode();
  const session = sessionFromCode(code);
  S.role = 'host';
  S.session = session;
  S.code = session.code;
  S.hostLease = null;
  S.hostSeen = Date.now();
  S.pending.clear();
  S.peers.clear();
  S.frameId = 0;
  S.captureFailures = 0;
  S.pendingShot = null;
  S.sendingShot = false;
  resetStage();
  startHostTimers();
  broadcastPresence();
  render();
  void sendChat(inviteText(code), true).then((sent) => {
    if (sent) note('已把邀请发到当前会话，并把邀请码显示在左侧。');
  });
  void captureTick();
}

async function pollHostStatus() {
  if (S.role !== 'host') return;
  try {
    const r = await call('cc:desktop.status');
    if (!r.ok) return;
    const st = r.status;
    if (!st.active) {
      if (S.session) void broadcast({ t: 'end' });
      cleanupSession();
      note('共享已停止或到期。');
      return;
    }
    if (S.hostLease && (!st.controller || st.controller.peer !== S.hostLease.peer)) {
      S.hostLease = null;
      void broadcast({ t: 'revoke' });
      renderControlPanel();
    }
    if (S.hostLease && st.controller) {
      S.hostLease.label = st.controller.label || S.hostLease.label;
    }
  } catch {
    // Keep UI; next poll retries.
  }
}

async function stopHost(reason) {
  if (S.role !== 'host') return;
  const session = S.session;
  if (session) {
    await sendFrame({ t: 'end', sid: session.sid, tag: session.tag }).catch(() => {});
  }
  try {
    await call('cc:desktop.stop');
  } catch {
    // Nothing to stop is fine.
  }
  cleanupSession();
  note(reason || '已停止共享并结束协作。');
}

function prunePeers(ttl = 10000) {
  const now = Date.now();
  for (const [id, p] of S.peers) {
    if (peerIsStale(p, now, ttl)) S.peers.delete(id);
  }
}

function addPeer(id, name) {
  if (!id) return;
  S.peers.set(id, { name: cleanName(name, '访客'), at: Date.now() });
}

function broadcastPresence() {
  if (S.role !== 'host' || !S.session) return;
  prunePeers();
  void broadcast({
    t: 'presence',
    host: '主机',
    peers: [...S.peers.values()].map((p) => p.name).slice(0, 16),
  });
}

async function captureTick() {
  if (S.role !== 'host') return;
  if (S.capturing) {
    S.captureTimer = window.setTimeout(() => void captureTick(), 400);
    return;
  }
  S.capturing = true;
  try {
    const p = screenPreset(S.quality);
    const r = await call('cc:desktop.capture', { width: p.width, quality: p.quality });
    if (!r.ok) throw new Error(r.error || '截图失败');
    S.captureFailures = 0;
    S.frameId = (S.frameId + 1) % 1000000000;
    const frames = buildScreenFrames(S.session, S.frameId, r.jpeg_base64, r.width, r.height);
    if (frames) {
      S.pendingShot = frames;
      if (!S.sendingShot) void pumpShots();
      $('frameInfo').textContent = `已发送第 ${S.frameId} 帧 · ${r.width}×${r.height} · ${r.bytes} B`;
    } else {
      $('frameInfo').textContent = '这一帧太大已跳过，试试切换到更流畅画质';
    }
  } catch (e) {
    S.captureFailures += 1;
    if (S.captureFailures === 1) note('截屏失败：' + friendlyErr(e), 'warn');
    if (S.captureFailures >= 5) {
      await stopHost('连续截屏失败，已自动停止共享。');
      return;
    }
  }
  S.capturing = false;
  if (S.role === 'host') {
    S.captureTimer = window.setTimeout(() => void captureTick(), 1100);
  }
}

async function pumpShots() {
  if (S.sendingShot) return;
  S.sendingShot = true;
  while (S.role === 'host' && S.pendingShot) {
    const frames = S.pendingShot;
    S.pendingShot = null;
    for (const f of frames) {
      if (S.role !== 'host') break;
      const r = await sendFrame(f);
      if (!r.ok) break;
    }
  }
  S.sendingShot = false;
}

function renderControlPanel() {
  const active = S.role === 'host';
  $('controlPanel').hidden = !active;
  if (!active) return;
  const hasLease = !!S.hostLease;
  $('controlState').textContent = hasLease ? '控制中' : '无人控制';
  $('leaseRow').hidden = !hasLease;
  if (hasLease) {
    const left = Math.max(0, Math.ceil((S.hostLease.until - Date.now()) / 1000));
    $('leaseText').textContent = `「${S.hostLease.label}」正在控制 · 剩余 ${fmtTime(left)}`;
  }
  const list = $('pendingList');
  list.textContent = '';
  if (S.hostLease) return;
  for (const [key, p] of S.pending) {
    const row = document.createElement('div');
    row.className = 'pending-item';
    const name = document.createElement('span');
    name.className = 'name';
    name.textContent = `「${p.name}」请求控制`;
    const btns = document.createElement('span');
    btns.className = 'btn-row';
    const allow = document.createElement('button');
    allow.type = 'button';
    allow.className = 'btn primary tiny-btn';
    allow.textContent = S.busyGrant ? '确认中…' : '允许 2 分钟';
    allow.disabled = S.busyGrant || !hasService('input');
    allow.addEventListener('click', () => void grantControl(p));
    const deny = document.createElement('button');
    deny.type = 'button';
    deny.className = 'btn tiny-btn';
    deny.textContent = '拒绝';
    deny.addEventListener('click', () => {
      S.pending.delete(key);
      void broadcast({ t: 'revoke', req: p.reqId });
      renderControlPanel();
    });
    btns.appendChild(allow);
    btns.appendChild(deny);
    row.appendChild(name);
    row.appendChild(btns);
    list.appendChild(row);
  }
}

async function grantControl(p) {
  if (S.role !== 'host' || S.hostLease || S.busyGrant) return;
  if (!hasService('input')) {
    return note('本机未授权输入控制（input:control），去扩展设置允许后再试', 'bad');
  }
  S.busyGrant = true;
  renderControlPanel();
  try {
    const r = await call('cc:desktop.grant', { peer: p.peer, label: p.name, seconds: 120 });
    if (!r.ok) throw new Error(r.error || '未授权');
    const lease = r.lease;
    S.hostLease = {
      token: lease.token,
      peer: lease.peer,
      label: cleanName(lease.label, p.name),
      until: Date.now() + (Number(lease.expires_in) || 120) * 1000,
    };
    S.pending.delete(p.reqId);
    await broadcast({
      t: 'lease',
      req: p.reqId,
      token: lease.token,
      expires_in: Number(lease.expires_in) || 120,
      label: S.hostLease.label,
    });
    note(`已允许「${S.hostLease.label}」控制本机 2 分钟；随时可以收回。`);
  } catch (e) {
    S.pending.delete(p.reqId);
    await broadcast({ t: 'revoke', req: p.reqId });
    note('未授权控制：' + friendlyErr(e), 'warn');
  } finally {
    S.busyGrant = false;
    renderControlPanel();
  }
}

async function revokeControl() {
  if (S.role !== 'host') return;
  try {
    await call('cc:desktop.revoke');
  } catch {
    // Ignore; state below still stops forwarding input.
  }
  const had = !!S.hostLease;
  S.hostLease = null;
  await broadcast({ t: 'revoke' });
  if (had) note('已收回控制权。');
  renderControlPanel();
}

function handleRemoteInput(f) {
  if (S.role !== 'host' || !S.hostLease || f.token !== S.hostLease.token) return;
  if (!Array.isArray(f.events) || !f.events.length) return;
  const events = f.events.slice(0, 32);
  void call('cc:desktop.input', { token: f.token, events })
    .then((r) => {
      if (!r.ok) {
        const err = String(r.error || '');
        if (/failsafe|revoked|lease|token|not active|denied|expired/i.test(err)) {
          S.hostLease = null;
          void broadcast({ t: 'revoke' });
          renderControlPanel();
          if (/failsafe/i.test(err)) note('访客把鼠标移到了左上角，控制已紧急断开。', 'warn');
        }
      }
    })
    .catch(() => {});
}

// ---------------------------------------------------------------------------
// Guest flow
// ---------------------------------------------------------------------------

function startGuestTimers() {
  clearTimers();
  addInterval(() => {
    if (S.role !== 'guest') return;
    void sendFrame({
      t: 'ping',
      sid: S.session.sid,
      tag: S.session.tag,
      name: S.name,
    });
    prunePeers();
    render();
  }, 3000);
  S.leaseTimer = window.setInterval(() => {
    if (S.role !== 'guest') return;
    if (S.guestLease && Date.now() >= S.guestLease.until) {
      S.guestLease = null;
      S.inputQueue = [];
      note('2 分钟控制时间到了，已自动停止输入。');
      render();
      return;
    }
    if (S.guestLease) renderControlBar();
  }, 500);
  S.timers.push(S.leaseTimer);
  S.reassembler = createReassembler();
}

async function joinGuest() {
  if (S.role !== 'idle') return;
  savePrefs();
  const input = $('joinCode').value;
  const code = normalizeCode(input);
  if (!code) return note('邀请码格式不对：应为 12 位字母数字，例如 ABCD-EFGH-JKLM', 'warn');
  if (!hasService('realtime')) return note('缺少好友实时网络权限（access:network）', 'bad');
  try {
    await ensureJoined();
  } catch (e) {
    return note('加入失败：' + friendlyErr(e), 'bad');
  }
  S.session = sessionFromCode(code);
  S.code = code;
  S.role = 'guest';
  S.hostName = '主机';
  S.hostSeen = 0;
  S.guestLease = null;
  S.myReq = null;
  S.currentFrame = 0;
  S.lastMovePos = null;
  resetStage();
  startGuestTimers();
  await sendFrame({ t: 'join', sid: S.session.sid, tag: S.session.tag, name: S.name });
  note('已加入协作。等待主机画面；需要的话点「请求控制」。');
  render();
}

async function sendLeave() {
  if (S.role !== 'guest' || !S.session) return;
  await sendFrame({
    t: 'leave',
    sid: S.session.sid,
    tag: S.session.tag,
    name: S.name,
  }).catch(() => {});
}

function endGuest(reason) {
  if (S.role !== 'guest') return;
  const msg = reason || '已退出协作。';
  cleanupSession();
  note(msg);
}

function requestControl() {
  if (S.role !== 'guest' || S.guestLease || S.myReq) return;
  S.myReq = 'rq' + randomCode().slice(0, 10).toLowerCase();
  void sendFrame({
    t: 'req',
    sid: S.session.sid,
    tag: S.session.tag,
    req: S.myReq,
    name: S.name,
  });
  note('已发出控制请求，等主机在当前电脑上确认。');
  render();
}

function renderControlBar() {
  const show = S.role === 'guest' && !!S.guestLease;
  $('controlBar').hidden = !show;
  $('stage').classList.toggle('controlling', show);
  if (!show) return;
  const left = Math.max(0, Math.ceil((S.guestLease.until - Date.now()) / 1000));
  $('controlText').textContent = `你正在控制主机「${S.hostName}」· 剩余 ${fmtTime(left)}`;
}

function guestCanControl() {
  return (
    S.role === 'guest' &&
    !!S.guestLease &&
    Date.now() < S.guestLease.until &&
    S.currentFrame > 0 &&
    !!S.session
  );
}

function queueInput(events) {
  if (!guestCanControl()) return;
  S.inputQueue.push(...events);
  if (S.inputQueue.length >= 24) {
    flushInput();
    return;
  }
  if (!S.inputTimer) {
    S.inputTimer = window.setTimeout(flushInput, 60);
  }
}

function flushInput() {
  if (S.inputTimer) {
    window.clearTimeout(S.inputTimer);
    S.inputTimer = null;
  }
  if (!guestCanControl()) {
    S.inputQueue = [];
    return;
  }
  const batch = S.inputQueue.splice(0, 24);
  if (!batch.length) return;
  void sendFrame({
    t: 'input',
    sid: S.session.sid,
    tag: S.session.tag,
    token: S.guestLease.token,
    events: batch,
  });
}

function sendSpecialKey(combo) {
  if (!guestCanControl()) return;
  queueInput([{ t: 'key', key: combo }]);
  flushInput();
}

function sendControlText() {
  if (!guestCanControl()) return;
  const input = $('controlTextInput');
  const text = input.value;
  if (!text.trim()) return;
  queueInput([{ t: 'text', text: text.slice(0, 500) }]);
  flushInput();
  input.value = '';
  input.focus();
}

function showScreen(done) {
  const img = $('screenImg');
  img.src = 'data:image/jpeg;base64,' + done.b64;
  img.hidden = false;
  $('stageEmpty').hidden = true;
  $('stageWait').hidden = true;
  $('stageMeta').textContent = `${done.width || '?'}×${done.height || '?'} · ${done.chunks} 块`;
}

function onStagePointerMove(ev) {
  if (!guestCanControl()) return;
  if (ev.target && ev.target.closest && ev.target.closest('.control-bar')) return;
  const now = Date.now();
  if (now - S.lastMoveAt < 65) return;
  const rect = $('screenImg').getBoundingClientRect();
  const pos = normalizePointer(ev.clientX, ev.clientY, rect);
  if (
    S.lastMovePos &&
    Math.abs(pos.x - S.lastMovePos.x) < 0.001 &&
    Math.abs(pos.y - S.lastMovePos.y) < 0.001
  ) {
    return;
  }
  S.lastMoveAt = now;
  S.lastMovePos = pos;
  queueInput([{ t: 'move', x: Number(pos.x.toFixed(4)), y: Number(pos.y.toFixed(4)) }]);
}

function onStageClick(ev) {
  if (!guestCanControl()) return;
  if (ev.target && ev.target.closest && ev.target.closest('.control-bar')) return;
  const rect = $('screenImg').getBoundingClientRect();
  const pos = normalizePointer(ev.clientX, ev.clientY, rect);
  queueInput([
    { t: 'click', x: Number(pos.x.toFixed(4)), y: Number(pos.y.toFixed(4)), button: 'left' },
  ]);
  flushInput();
}

function onStageContextMenu(ev) {
  if (!guestCanControl()) return;
  if (ev.target && ev.target.closest && ev.target.closest('.control-bar')) return;
  ev.preventDefault();
  const rect = $('screenImg').getBoundingClientRect();
  const pos = normalizePointer(ev.clientX, ev.clientY, rect);
  queueInput([
    { t: 'click', x: Number(pos.x.toFixed(4)), y: Number(pos.y.toFixed(4)), button: 'right' },
  ]);
  flushInput();
}

function onStageWheel(ev) {
  if (!guestCanControl()) return;
  if (ev.target && ev.target.closest && ev.target.closest('.control-bar')) return;
  ev.preventDefault();
  const dy = clampWheel(ev.deltaY);
  queueInput([{ t: 'wheel', dy }]);
}

// ---------------------------------------------------------------------------
// Network frames
// ---------------------------------------------------------------------------

function onNetEvent(ev) {
  let f;
  try {
    f = JSON.parse(ev.payload);
  } catch {
    return;
  }
  if (!f || typeof f !== 'object' || !S.session || !S.role || S.role === 'idle') return;
  if (f.sid !== S.session.sid || f.tag !== S.session.tag) return;

  if (S.role === 'host') {
    switch (f.t) {
      case 'join':
      case 'ping':
        addPeer(ev.from, f.name);
        if (f.t === 'join') {
          broadcastPresence();
          note(`「${cleanName(f.name, '访客')}」加入了协作。`);
        }
        render();
        break;
      case 'leave':
        S.peers.delete(ev.from);
        if (S.hostLease && S.hostLease.peer === ev.from) {
          S.hostLease = null;
          void call('cc:desktop.revoke').catch(() => {});
          void broadcast({ t: 'revoke' });
          note('控制者已离开，控制权已收回。');
        }
        render();
        break;
      case 'req':
        if (!S.hostLease) {
          const reqId = typeof f.req === 'string' ? f.req : ev.from;
          S.pending.set(reqId, {
            peer: ev.from,
            name: cleanName(f.name, '访客'),
            reqId,
          });
          notify(`有访客（${cleanName(f.name, '访客')}）请求控制这台电脑`);
          note(`「${cleanName(f.name, '访客')}」请求控制，请在左侧确认。`, 'warn');
          renderControlPanel();
        }
        break;
      case 'input':
        handleRemoteInput(f);
        break;
      default:
        break;
    }
    return;
  }

  // Guest side
  switch (f.t) {
    case 'presence':
      S.hostName = cleanName(f.host, '主机');
      S.hostSeen = Date.now();
      S.remotePeerCount = Array.isArray(f.peers) ? f.peers.length : 0;
      break;
    case 'scr': {
      const done = S.reassembler.push(f);
      if (done) {
        S.currentFrame += 1;
        S.lastFrameAt = Date.now();
        showScreen(done);
        if (S.currentFrame === 1) render();
      }
      break;
    }
    case 'lease':
      if (S.myReq && f.req === S.myReq && typeof f.token === 'string') {
        S.myReq = null;
        S.guestLease = {
          token: f.token,
          until: Date.now() + (Number(f.expires_in) || 120) * 1000,
          label: cleanName(f.label, '访客'),
        };
        note('主机同意了！你现在可以控制鼠标键盘，持续 2 分钟；鼠标移到主机屏幕左上角可紧急断开。');
        notify('已获得远程控制权（2 分钟）');
        render();
      }
      break;
    case 'revoke':
      if (S.guestLease || S.myReq) {
        S.guestLease = null;
        S.myReq = null;
        S.inputQueue = [];
        note('主机没有同意或已收回控制权。');
        render();
      }
      break;
    case 'end':
      endGuest('主机已结束共享。');
      break;
    default:
      break;
  }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

function render() {
  if (!S.init) return;
  const role = S.role;
  $('badge').textContent =
    role === 'host' ? '本机共享中' : role === 'guest' ? (S.guestLease ? '控制中' : '已加入') : '未开始';
  $('badge').className =
    'badge ' + (role === 'host' || (role === 'guest' && S.guestLease) ? 'busy' : role === 'guest' ? 'on' : 'off');
  $('subtitle').textContent =
    role === 'host'
      ? '你正在共享本机桌面；好友和会话里的 AI 助手可一起看画面、讨论和申请控制'
      : role === 'guest'
        ? `已加入协作，主机：${S.hostName || '主机'}`
        : '邀请好友与 AI 助手一起看本机桌面、讨论和接手操作';

  $('startCard').hidden = role !== 'idle';
  $('sessionCard').hidden = role === 'idle';
  $('inviteCard').hidden = role !== 'host';
  $('hostActions').hidden = role !== 'host';
  $('guestActions').hidden = role !== 'guest';
  $('startBtn').disabled = role !== 'idle' || !hasService('screen');
  $('startHint').textContent = hasService('screen')
    ? '开始前宿主会单独确认；共享期间窗口顶部有宿主控制的红色提示条。'
    : '本机还没开放 screen:capture：去 设置 → 扩展 → 协同开发 打开权限并启用插件。';

  if (role === 'host' && S.session) {
    $('inviteCode').textContent = sessionFromCode(S.session.code).display;
    $('participantCount').textContent = `${S.peers.size} 位访客在线`;
    const ul = $('participants');
    ul.textContent = '';
    const hostLi = document.createElement('li');
    hostLi.textContent = '主机（我，本机）';
    ul.appendChild(hostLi);
    for (const p of S.peers.values()) {
      const li = document.createElement('li');
      li.textContent = p.name;
      ul.appendChild(li);
    }
    $('stageTitle').textContent = '本机屏幕共享中';
  }
  if (role === 'guest' && S.session) {
    $('guestStatus').textContent = S.guestLease
      ? '控制中'
      : S.myReq
        ? '等待主机确认'
        : S.currentFrame > 0
          ? `已收到 ${S.currentFrame} 帧`
          : '等待主机画面';
    $('requestControl').hidden = !!S.guestLease || !!S.myReq;
    $('requestControl').disabled = false;
    $('guestNote').textContent = S.guestLease
      ? '现在可以直接点画面、用滚轮和键盘按钮控制主机；控制权 2 分钟后自动到期。'
      : S.myReq
        ? '已经发出请求，等主机在电脑上点确认（主机会看到系统确认框）。'
        : '请求控制会发到主机；主机同意后你才能操作画面，一次 2 分钟。';
    $('stageWait').hidden = S.currentFrame > 0;
    $('stageTitle').textContent = S.currentFrame > 0 ? `正在看「${S.hostName}」的屏幕` : '等待主机画面';
  }
  if (role === 'idle') {
    $('stageTitle').textContent = '还没开始协作';
  }

  // Session summary card
  if (role !== 'idle') {
    const info = $('sessionInfo');
    info.textContent = '';
    const add = (label, value) => {
      const row = document.createElement('div');
      const b = document.createElement('b');
      b.textContent = label + '：';
      row.appendChild(b);
      row.appendChild(document.createTextNode(value));
      info.appendChild(row);
    };
    if (role === 'host') {
      add('身份', '发起人（本机）');
      add('邀请码', formatCode(S.session.code));
      add('画面', '本机主屏幕，最长 30 分钟');
      add('控制', S.hostLease ? `「${S.hostLease.label}」控制中` : '无人控制');
    } else {
      add('身份', `访客（${S.name}）`);
      add('主机', S.hostName || '主机');
      add('画面', S.currentFrame > 0 ? `收到 ${S.currentFrame} 帧` : '等待中');
      add('控制', S.guestLease ? '你正在控制' : S.myReq ? '等待主机同意' : '未申请');
    }
    const btns = $('sessionBtns');
    btns.textContent = '';
    if (role === 'host') {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'btn danger';
      b.textContent = '停止共享';
      b.addEventListener('click', () => void stopHost());
      btns.appendChild(b);
      const copy = document.createElement('button');
      copy.type = 'button';
      copy.className = 'btn';
      copy.textContent = '复制邀请码';
      copy.addEventListener('click', () => void copyInvite());
      btns.appendChild(copy);
    } else {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'btn';
      b.textContent = '退出协作';
      b.addEventListener('click', () => void leaveGuest());
      btns.appendChild(b);
    }
  }

  renderControlPanel();
  renderControlBar();
  renderPermissions();
  renderMessages();
}

async function copyInvite() {
  if (!S.session) return;
  try {
    const r = await call('cc:clipboard.set', { text: inviteText(S.session.code) });
    if (!r.ok) throw new Error(r.error || '复制失败');
    note('邀请已复制（宿主 60 秒后自动恢复剪贴板）。');
  } catch (e) {
    note('复制失败：' + friendlyErr(e), 'warn');
  }
}

async function leaveGuest() {
  if (S.role !== 'guest') return;
  await sendLeave();
  endGuest('已退出协作。');
}

function renderPermissions() {
  const defs = [
    ['realtime', '好友实时'],
    ['screen', '本机截屏'],
    ['input', '本机键鼠'],
    ['chat', '发到会话'],
    ['messages', '读会话'],
    ['clipboard', '复制邀请码'],
    ['storage', '保存偏好'],
  ];
  const box = $('permChips');
  box.textContent = '';
  for (const [svc, label] of defs) {
    const chip = document.createElement('span');
    const ok = hasService(svc);
    chip.className = 'chip ' + (ok ? 'ok' : 'no');
    chip.textContent = (ok ? '✓ ' : '○ ') + label;
    box.appendChild(chip);
  }
  const missing = [];
  if (!hasService('realtime')) missing.push('access:network（实时房间）');
  if (!hasService('screen')) missing.push('screen:capture（发起共享本机时）');
  if (!hasService('input')) missing.push('input:control（允许访客控制本机时）');
  if (!hasService('chat')) missing.push('send:messages:text（发邀请到会话）');
  $('permHint').textContent = missing.length
    ? `本机还缺：${missing.join('、')}。到 设置 → 扩展 → 协同开发 里打开对应权限并启用插件；访客只看别人屏幕不需要本机开截屏/键鼠。`
    : '本机所需权限都已开启；每次开始共享和授权控制仍会由宿主单独确认。';
}

function applyTheme(theme) {
  if (!theme || !theme.surface) return;
  const root = document.documentElement.style;
  const dark = !!theme.dark;
  root.setProperty('--cc-bg', dark ? '#10141a' : '#f5f7fa');
  root.setProperty('--cc-surface', theme.surface || (dark ? '#171c24' : '#ffffff'));
  root.setProperty('--cc-ink', theme.ink || (dark ? '#e6e8eb' : '#17202a'));
  root.setProperty('--cc-primary', theme.primary || '#2f6fed');
  root.setProperty('--cc-accent', theme.accent || '#0ea5a4');
  root.setProperty('--cc-line', dark ? '#2d3642' : '#d8dee8');
  root.setProperty('--cc-muted', dark ? '#93a3b8' : '#667085');
  if (theme.backdrop === 'meteor') {
    document.body.style.background =
      'radial-gradient(circle at 80% 0%, rgba(138,180,255,.10), transparent 40%), var(--cc-bg)';
  }
}

async function loadPrefs() {
  try {
    const r = await call('cc:storage.get', { key: 'prefs' });
    if (r.ok && r.value) {
      const p = JSON.parse(r.value);
      if (p && typeof p.name === 'string') S.name = cleanName(p.name, S.name);
      if (p && ['low', 'medium', 'high'].includes(p.quality)) S.quality = p.quality;
    }
  } catch {
    // Fresh install: defaults are fine.
  }
  $('guestName').value = S.name;
  $('startQuality').value = S.quality;
}

function savePrefs() {
  if (!hasService('storage')) return;
  S.name = cleanName($('guestName').value, S.name);
  S.quality = $('startQuality').value || S.quality;
  void call('cc:storage.set', {
    key: 'prefs',
    value: JSON.stringify({ name: S.name, quality: S.quality }),
  }).catch(() => {});
}

async function onInit(init) {
  S.init = init;
  S.services = new Set(Array.isArray(init.services) ? init.services : []);
  S.rooms = new Set(Array.isArray(init.rooms) ? init.rooms : []);
  S.chatId = init.chatId || '';
  S.chatType = init.chatType || '';
  S.chatName = init.chatName || '';
  S.locale = init.locale || 'zh-CN';
  applyTheme(init.theme);
  $('boot').hidden = true;
  $('app').hidden = false;
  S.name = '访客' + randomCode().slice(0, 2);

  bindUi();
  await loadPrefs();
  render();
  parent.postMessage({ type: 'cc:ready' }, '*');

  if (hasService('realtime') && !S.rooms.has(ROOM)) {
    note('清单缺少 collab 实时房间声明，协作无法工作', 'bad');
  }
  if (!hasService('messages')) {
    $('msgs').textContent = '';
  } else {
    await refreshMessages();
    // Not in S.timers: message polling survives starting/stopping a session.
    window.setInterval(() => {
      if (document.visibilityState === 'visible') void refreshMessages();
    }, 7000);
  }
}

function onHostMessage(data) {
  if (!data || typeof data !== 'object') return;
  if (data.type === 'cc:init') {
    void onInit(data);
    return;
  }
  if (data.type === 'cc:net.event') {
    onNetEvent(data);
    return;
  }
  if (data.type === 'cc:host') return;
  replyMessage(data);
}

function bindUi() {
  if (S.uiBound) return;
  S.uiBound = true;
  $('startQuality').addEventListener('change', () => {
    S.quality = $('startQuality').value;
    savePrefs();
  });
  $('guestName').addEventListener('change', savePrefs);
  $('joinCode').addEventListener('input', (ev) => {
    const raw = ev.target.value.toUpperCase().replace(/[^A-Z0-9]/g, '').slice(0, 12);
    ev.target.value = raw.length > 4 ? raw.replace(/(.{4})(?=.)/g, '$1-') : raw;
  });
  $('startBtn').addEventListener('click', () => void startHost());
  $('joinBtn').addEventListener('click', () => void joinGuest());
  $('stopHost').addEventListener('click', () => void stopHost());
  $('leaveGuest').addEventListener('click', () => void leaveGuest());
  $('requestControl').addEventListener('click', requestControl);
  $('revokeControl').addEventListener('click', () => void revokeControl());
  $('copyInvite').addEventListener('click', () => void copyInvite());
  $('sendInvite').addEventListener('click', () => {
    if (S.session) void sendChat(inviteText(S.session.code));
  });
  $('refreshMsgs').addEventListener('click', () => void refreshMessages());
  $('sendMsg').addEventListener('click', () => {
    const input = $('msgInput');
    const text = input.value;
    if (!text.trim()) return;
    void sendChat(text).then((ok) => {
      if (ok) {
        input.value = '';
        void refreshMessages();
      }
    });
  });
  $('msgInput').addEventListener('keydown', (ev) => {
    if ((ev.ctrlKey || ev.metaKey) && ev.key === 'Enter') {
      ev.preventDefault();
      $('sendMsg').click();
    }
  });

  // Stage remote input (guest with an active lease only)
  const stage = $('stage');
  stage.addEventListener('pointermove', onStagePointerMove);
  stage.addEventListener('click', onStageClick);
  stage.addEventListener('contextmenu', onStageContextMenu);
  stage.addEventListener('wheel', onStageWheel, { passive: false });
  $('controlBar').addEventListener('click', (ev) => {
    ev.stopPropagation();
    const btn = ev.target.closest('button[data-key]');
    if (btn) sendSpecialKey(btn.getAttribute('data-key'));
  });
  $('controlTextSend').addEventListener('click', sendControlText);
  $('controlTextInput').addEventListener('keydown', (ev) => {
    if (ev.key === 'Enter') {
      ev.preventDefault();
      sendControlText();
    }
  });

  window.addEventListener('beforeunload', () => {
    if (S.role === 'guest') void sendLeave();
    if (S.role === 'host') {
      parent.postMessage({ type: 'cc:desktop.stop', rid: ridSeq++ }, '*');
    }
  });
}

// Listen before cc:init arrives: the host posts it on iframe load, possibly
// before any async work in onInit finishes.
window.addEventListener('message', (ev) => onHostMessage(ev && ev.data));

// The script is loaded after #boot/#app exist; wait for cc:init from the host.
if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', () => {});
}