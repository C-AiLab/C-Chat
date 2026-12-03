// 群聊国际象棋 · 视图脚本
//
// 三件事：把规则跑起来（engine.js）、把一步棋同步给同一局的人（房间帧）、
// 把「谁在下、谁在看、谁刚递了句话」画出来。
//
// 同步策略是「整盘重放」而不是「增量事件」：每一步都带上完整走法表，收到的
// 一方从初始局面重放一遍。棋局短，重放比做一致性协议便宜得多，也不会因为
// 丢一帧就把棋盘走歪。帧里只放 uci 走法，SAN 由本地重新算，两台机器看到的
// 棋谱因此严格一致。

import * as E from './engine.js';
import { connectBridge } from './bridge.js';

const ROOM = 'chess';
const HEARTBEAT_MS = 20_000;
const PEER_TTL_MS = 65_000;
const MAX_HINTS = 30;

const GLYPH = { K: '♚', Q: '♛', R: '♜', B: '♝', N: '♞', P: '♟' };
const PIECE_NAME = { k: '王', q: '后', r: '车', b: '象', n: '马', p: '兵' };

const TEXT = {
  zh: {
    connecting: '正在连上这一局…',
    ready: '准备开局',
    turnOf: (n) => `第 ${n} 回合 · 轮到${n}方`,
    white: '白方',
    black: '黑方',
    phaseWhite: '白方走棋',
    phaseBlack: '黑方走棋',
    check: '将军',
    checkmate: (w) => `${w}将死，${w}胜`,
    stalemate: '逼和，和棋',
    drawMaterial: '子力不足，和棋',
    drawFifty: '50 回合未吃子未动兵，和棋',
    resigned: (w) => `${w}胜（对方认输）`,
    yourMove: '轮到你了：点一个自己的棋子',
    watchOnly: '你在旁观，不能落子',
    pickSide: '先选一边（我要执白 / 我要执黑）才能落子',
    notYourTurn: '现在不是你的回合',
    selected: (p, sq) => `已选 ${sq} ${p}`,
    preview: (sq) => `落点 ${sq} · 再点一次 ${sq} 走这步，点别处改落点`,
    moved: (san) => `走了 ${san}`,
    needSide: '这一局还没有你的位置',
    gameOver: '这一局已经结束',
    newGame: '新开一局',
    confirmNew: '清空棋盘，重新开一局？',
    noStorage: '宿主没有给存储权限：这一局只在当前窗口有效',
    noNet: '房间还没连上：对面暂时收不到你的走法',
    sentNobody: '房间里没有其他人：这步只落在你这边',
    hintOnlySide: '这句话只有那一方能看见',
    markOn: '点棋盘上任意一格做标注',
    markOff: '标注已取消',
    copyOk: '棋谱已复制',
    copyFail: '复制失败，请手动选择棋谱文本',
    hintFrom: (who, side) => `— ${who} 给了${side}一条指导`,
    hintMasked: '内容仅那一方可见',
    hintMine: (who, side) => `${who} → ${side}：`,
    result: '本局结果',
    playing: '进行中',
    movesEmpty: '还没有走子',
    emptySeat: '空位',
    last: (san) => `上一手 ${san}`,
    spectators: (n) => `旁观 ${n}`,
    resignedBtn: '认输',
    exportPgn: '复制 PGN',
    hintPlaceholder: '只对那一方可见',
    hintSend: '递话',
    markBtn: '标注落点',
    promo: '升变成什么？',
  },
  en: {
    connecting: 'Connecting to this game…',
    ready: 'Ready to start',
    turnOf: (n) => `Move ${n} · ${n} to play`,
    white: 'White',
    black: 'Black',
    phaseWhite: 'White to move',
    phaseBlack: 'Black to move',
    check: 'Check',
    checkmate: (w) => `${w} wins by checkmate`,
    stalemate: 'Stalemate — draw',
    drawMaterial: 'Insufficient material — draw',
    drawFifty: 'Fifty-move rule — draw',
    resigned: (w) => `${w} wins by resignation`,
    yourMove: 'Your move: pick one of your pieces',
    watchOnly: 'You are watching — the board is read-only',
    pickSide: 'Claim a side first (I take White / I take Black)',
    notYourTurn: 'Not your turn',
    selected: (p, sq) => `${sq} ${p} selected`,
    preview: (sq) => `Target ${sq} · tap ${sq} again to move, tap elsewhere to change`,
    moved: (san) => `Played ${san}`,
    needSide: 'You have no seat in this game yet',
    gameOver: 'This game is over',
    newGame: 'New game',
    confirmNew: 'Clear the board and start over?',
    noStorage: 'No storage grant: this game lives only in this window',
    noNet: 'Room not connected: opponents cannot see your moves yet',
    sentNobody: 'Nobody else is in the room: this move stayed with you',
    hintOnlySide: 'Only that side can read this',
    markOn: 'Tap any square to mark it',
    markOff: 'Mark cleared',
    copyOk: 'PGN copied',
    copyFail: 'Copy failed — select the PGN text manually',
    hintFrom: (who, side) => `— ${who} gave ${side} a note`,
    hintMasked: 'content visible to that side only',
    hintMine: (who, side) => `${who} → ${side}: `,
    result: 'Result',
    playing: 'In progress',
    movesEmpty: 'No moves yet',
    emptySeat: 'Empty seat',
    last: (san) => `Last move ${san}`,
    spectators: (n) => `${n} watching`,
    resignedBtn: 'Resign',
    exportPgn: 'Copy PGN',
    hintPlaceholder: 'visible to that side only',
    hintSend: 'Send note',
    markBtn: 'Mark a square',
    promo: 'Promote to?',
  },
};

const bridge = connectBridge();
bridge.boot();

const T = TEXT.zh;

const S = {
  gameId: 'local',
  chatName: '',
  locale: 'zh',
  me: { side: null, name: '' },
  sides: { w: null, b: null },
  moves: [],
  resigned: null,
  hints: [],
  selected: null,
  preview: null,
  markMode: false,
  markSquares: [],
  peers: new Map(),
  lastMove: null,
  flash: null,
  pendingPromo: null,
  pos: E.initial(),
  status: 'playing',
  storageOk: true,
  netOk: false,
  notifiedResult: null,
};

const $ = (id) => document.getElementById(id);
const el = {
  boot: $('boot'),
  app: $('app'),
  phase: $('phase'),
  turn: $('turn'),
  myname: $('myname'),
  spectators: $('spectators'),
  board: $('board'),
  promo: $('promo'),
  promoChoices: $('promo-choices'),
  hintline: $('hintline'),
  claimW: $('claim-w'),
  claimB: $('claim-b'),
  resign: $('resign'),
  newgame: $('newgame'),
  players: $('players'),
  result: $('result'),
  moves: $('moves'),
  lastmove: $('lastmove'),
  copyPgn: $('copy-pgn'),
  hintTo: $('hint-to'),
  hintText: $('hint-text'),
  hintSend: $('hint-send'),
  hintMark: $('hint-mark'),
  hintMarkState: $('hint-mark-state'),
  hints: $('hints'),
  note: $('note'),
};

// ---------------------------------------------------------------------------
// 局面
// ---------------------------------------------------------------------------

function replay(moves) {
  let pos = E.initial();
  for (const uci of moves) {
    const from = E.squareIndex(uci.slice(0, 2));
    const to = E.squareIndex(uci.slice(2, 4));
    const promo = uci.length > 4 ? uci[4] : 'q';
    const r = E.play(pos, from, to, promo);
    if (!r) return null;
    pos = r.state;
  }
  return pos;
}

function syncPosition() {
  const pos = replay(S.moves);
  if (!pos) {
    // 本地走法表坏了：保留能走的部分，宁可少一步也不能画一个假棋盘
    S.moves = S.moves.slice(0, -1);
    return syncPosition();
  }
  S.pos = pos;
  S.status = E.status(pos);
  const hist = pos.history;
  S.lastMove = hist.length ? { from: hist.at(-1).from, to: hist.at(-1).to } : null;
}

const sideLabel = (side) => (side === 'w' ? T.white : T.black);
const nameOf = (side) => S.sides[side] || sideLabel(side);
const turnSide = () => S.pos.turn;
const isOver = () => ['checkmate', 'stalemate', 'draw-material', 'draw-fifty'].includes(S.status) || S.resigned !== null;
const canPlay = () => S.me.side !== null && !isOver() && turnSide() === S.me.side;

function resultText() {
  if (S.resigned) return T.resigned(sideLabel(S.resigned === 'w' ? 'b' : 'w'));
  switch (S.status) {
    case 'checkmate':
      return T.checkmate(sideLabel(turnSide() === 'w' ? 'b' : 'w'));
    case 'stalemate':
      return T.stalemate;
    case 'draw-material':
      return T.drawMaterial;
    case 'draw-fifty':
      return T.drawFifty;
    default:
      return T.playing;
  }
}

// ---------------------------------------------------------------------------
// 存储：一局一个键，读失败就降级为内存
// ---------------------------------------------------------------------------

const keyGame = () => `game:${S.gameId}`;
const keyMe = () => `me:${S.gameId}`;
const KEY_NAME = 'name';

let saveTimer = 0;
function save() {
  if (!S.storageOk) return;
  window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(() => {
    const payload = JSON.stringify({
      moves: S.moves,
      sides: S.sides,
      resigned: S.resigned,
      hints: S.hints.slice(-MAX_HINTS),
      at: Date.now(),
    });
    void bridge.storage.set(keyGame(), payload);
    void bridge.storage.set(keyMe(), JSON.stringify({ side: S.me.side }));
  }, 120);
}

async function load() {
  if (!bridge.has('storage')) {
    S.storageOk = false;
    return;
  }
  const [rawGame, rawMe, name] = await Promise.all([
    bridge.storage.get(keyGame()),
    bridge.storage.get(keyMe()),
    bridge.storage.get(KEY_NAME),
  ]);
  if (name) S.me.name = name;
  if (rawMe) {
    try {
      S.me.side = JSON.parse(rawMe).side ?? null;
    } catch {
      /* 坏数据当作没存过 */
    }
  }
  if (rawGame) {
    try {
      const g = JSON.parse(rawGame);
      S.moves = Array.isArray(g.moves) ? g.moves : [];
      S.sides = g.sides && typeof g.sides === 'object' ? { w: g.sides.w ?? null, b: g.sides.b ?? null } : S.sides;
      S.resigned = g.resigned ?? null;
      S.hints = Array.isArray(g.hints) ? g.hints.slice(-MAX_HINTS) : [];
    } catch {
      /* 坏存档不动棋盘 */
    }
  }
}

// ---------------------------------------------------------------------------
// 房间
// ---------------------------------------------------------------------------

function frame(type, extra = {}) {
  return JSON.stringify({ v: 1, type, game: S.gameId, by: S.me.name || '', at: Date.now(), ...extra });
}

async function announce() {
  if (!S.netOk) return;
  const r = await bridge.net.send(ROOM, frame('hello', { side: S.me.side }));
  if (r && r.reached === 0) S.netOk = true; // 房间里只有自己，不算错
}

async function broadcast(type, extra = {}) {
  if (!S.netOk) {
    note(T.noNet);
    return;
  }
  const r = await bridge.net.send(ROOM, frame(type, extra));
  if (r && r.ok === false) note(T.noNet);
  else if (r && r.reached === 0 && type !== 'hello') note(T.sentNobody);
}

function note(text, warn = false) {
  el.note.textContent = text || '';
  el.note.style.color = warn ? 'var(--danger)' : '';
}

function onFrame(ev) {
  let f;
  try {
    f = JSON.parse(ev.payload);
  } catch {
    return;
  }
  if (!f || f.v !== 1 || f.game !== S.gameId) return;
  const from = ev.from;
  if (from) S.peers.set(from, { name: f.by || '', at: Date.now(), side: f.side ?? null });

  switch (f.type) {
    case 'hello':
      renderSpectators();
      break;

    case 'claim':
      if (f.side === 'w' || f.side === 'b') {
        // 先到先得：已被别人占着就不改
        if (!S.sides[f.side] || S.sides[f.side] === f.by) {
          S.sides[f.side] = f.by || sideLabel(f.side);
          renderAll();
          save();
        }
      }
      break;

    case 'moves': {
      if (!Array.isArray(f.moves)) return;
      // 只接受「比本地更长的、并且本地是它前缀」的走法表
      if (f.moves.length <= S.moves.length) return;
      if (S.moves.some((m, i) => f.moves[i] !== m)) return;
      const pos = replay(f.moves);
      if (!pos) return;
      S.moves = f.moves.slice();
      syncPosition();
      S.selected = null;
      S.preview = null;
      renderAll();
      save();
      break;
    }

    case 'resign':
      if (f.side === 'w' || f.side === 'b') {
        S.resigned = f.side;
        renderAll();
        save();
      }
      break;

    case 'new':
      S.moves = [];
      S.resigned = null;
      S.hints = [];
      S.selected = null;
      S.preview = null;
      S.notifiedResult = null;
      syncPosition();
      renderAll();
      save();
      break;

    case 'hint':
      if (!f.to || typeof f.text !== 'string') return;
      S.hints.push({
        by: f.by || '?',
        to: f.to,
        text: String(f.text).slice(0, 120),
        marks: Array.isArray(f.marks) ? f.marks.slice(0, 4) : [],
        at: Date.now(),
      });
      S.hints = S.hints.slice(-MAX_HINTS);
      renderHints();
      renderBoard();
      save();
      break;

    default:
      break;
  }
}

// ---------------------------------------------------------------------------
// 渲染
// ---------------------------------------------------------------------------

let squares = [];

function buildBoard() {
  el.board.innerHTML = '';
  squares = [];
  for (let r = 0; r < 8; r++) {
    for (let c = 0; c < 8; c++) {
      const i = r * 8 + c;
      const b = document.createElement('button');
      b.type = 'button';
      b.className = `sq ${(r + c) % 2 === 0 ? 'light' : 'dark'}`;
      b.dataset.sq = String(i);
      b.addEventListener('click', () => onSquare(i));
      const file = document.createElement('span');
      file.className = 'coord-file';
      if (r === 7) file.textContent = E.FILES[c];
      const rank = document.createElement('span');
      rank.className = 'coord-rank';
      if (c === 0) rank.textContent = E.RANKS[r];
      b.append(file, rank);
      el.board.append(b);
      squares.push(b);
    }
  }
}

function legalTargets() {
  if (S.selected === null) return [];
  if (!canPlay()) return [];
  return E.legalMovesFrom(S.pos, S.selected);
}

function renderBoard() {
  const targets = legalTargets();
  const targetMap = new Map(targets.map((m) => [m.to, m]));
  const marked = new Set(S.markSquares);

  for (let i = 0; i < 64; i++) {
    const sq = squares[i];
    const p = S.pos.board[i];
    sq.className = `sq ${(E.rowOf(i) + E.colOf(i)) % 2 === 0 ? 'light' : 'dark'}`;
    sq.innerHTML = '';
    const file = document.createElement('span');
    file.className = 'coord-file';
    if (E.rowOf(i) === 7) file.textContent = E.FILES[E.colOf(i)];
    const rank = document.createElement('span');
    rank.className = 'coord-rank';
    if (E.colOf(i) === 0) rank.textContent = E.RANKS[E.rowOf(i)];
    sq.append(file, rank);

    if (p) {
      const span = document.createElement('span');
      const white = p === p.toUpperCase();
      span.className = `piece ${white ? 'w' : 'b'}`;
      span.textContent = GLYPH[p.toUpperCase()];
      sq.append(span);
    }

    if (targetMap.has(i)) {
      sq.classList.add('target');
      if (targetMap.get(i).capture) sq.classList.add('capture');
      sq.classList.add('playable');
    }
    if (i === S.selected) sq.classList.add('selected');
    if (i === S.preview) sq.classList.add('preview');
    if (marked.has(E.squareName(i))) sq.classList.add('marked');
    if (S.lastMove && (i === S.lastMove.from || i === S.lastMove.to)) sq.classList.add('justmoved');
    if (S.flash === i) sq.classList.add('confirmed');
    if (canPlay() && p && ((p === p.toUpperCase()) === (S.me.side === 'w'))) sq.classList.add('playable');
    if (S.markMode) sq.classList.add('playable');
  }
  if (S.flash !== null) {
    const at = S.flash;
    S.flash = null;
    window.setTimeout(() => squares[at] && squares[at].classList.remove('confirmed'), 520);
  }
}

function renderHeader() {
  if (isOver()) {
    el.phase.textContent = resultText();
    el.turn.textContent = '';
  } else {
    el.phase.textContent = turnSide() === 'w' ? T.phaseWhite : T.phaseBlack;
    el.turn.textContent = S.status === 'check' ? T.check : '';
  }
  el.spectators.textContent = T.spectators(spectatorCount());
  el.claimW.classList.toggle('mine', S.me.side === 'w');
  el.claimB.classList.toggle('mine', S.me.side === 'b');
  el.claimW.disabled = S.me.side !== null || (!!S.sides.w && S.sides.w !== S.me.name);
  el.claimB.disabled = S.me.side !== null || (!!S.sides.b && S.sides.b !== S.me.name);
  el.resign.disabled = !canPlay();
  // 打字时不要回写值，否则光标每帧都被拽到末尾
  if (document.activeElement !== el.myname) el.myname.value = S.me.name;
}

function renderPlayers() {
  const rows = ['w', 'b'].map((side) => {
    const div = document.createElement('div');
    div.className = 'player';
    if (!isOver() && turnSide() === side) div.classList.add('turn');
    const dot = document.createElement('span');
    dot.className = `dot ${side}`;
    const seated = !!S.sides[side];
    const who = document.createElement('span');
    who.className = seated ? 'who' : 'who empty';
    who.textContent = seated ? nameOf(side) : T.emptySeat;
    const tail = document.createElement('span');
    tail.className = 'side-name';
    if (!seated) tail.textContent = `· ${sideLabel(side)}`;
    else if (S.me.side === side) tail.textContent = `· ${sideLabel(side)} · 你`;
    else tail.textContent = `· ${sideLabel(side)}`;
    div.append(dot, who, tail);
    return div;
  });
  el.players.replaceChildren(...rows);

  if (isOver()) {
    el.result.hidden = false;
    el.result.textContent = `${T.result}：${resultText()}`;
  } else {
    el.result.hidden = true;
    el.result.textContent = '';
  }
}

function renderMoves() {
  const sans = S.pos.history.map((h) => h.san);
  const items = [];
  if (!sans.length) {
    const li = document.createElement('li');
    li.className = 'empty';
    li.textContent = T.movesEmpty;
    items.push(li);
  } else {
    for (let i = 0; i < sans.length; i += 2) {
      const no = document.createElement('span');
      no.className = 'no';
      no.textContent = `${i / 2 + 1}.`;
      const w = document.createElement('span');
      w.className = `san${i === sans.length - 1 ? ' current' : ''}`;
      w.textContent = sans[i];
      const b = document.createElement('span');
      b.className = `san${i + 1 === sans.length - 1 ? ' current' : ''}`;
      b.textContent = sans[i + 1] ?? '';
      items.push(no, w, b);
    }
  }
  el.moves.replaceChildren(...items);
  el.moves.scrollTop = el.moves.scrollHeight;
  el.lastmove.textContent = sans.length ? T.last(sans.at(-1)) : '';
}

function renderHints() {
  const items = S.hints.map((h) => {
    const li = document.createElement('li');
    const mine = S.me.side !== null && h.to === S.me.side;
    if (!mine) li.className = 'masked';
    if (mine) {
      li.textContent = `${T.hintMine(h.by, sideLabel(h.to))}${h.text}`;
      if (h.marks.length) {
        const m = document.createElement('span');
        m.style.color = 'var(--muted)';
        m.textContent = ` （${h.marks.join(' ')}）`;
        li.append(m);
      }
    } else {
      li.textContent = `${T.hintFrom(h.by, sideLabel(h.to))} · ${T.hintMasked}`;
    }
    return li;
  });
  el.hints.replaceChildren(...items);
  el.hints.scrollTop = el.hints.scrollHeight;
}

function renderAll() {
  renderHeader();
  renderPlayers();
  renderBoard();
  renderMoves();
  renderHints();
  renderHintState();
  checkFinishNotice();
}

function renderSpectators() {
  el.spectators.textContent = T.spectators(spectatorCount());
}

function spectatorCount() {
  const now = Date.now();
  let n = 0;
  for (const [, p] of S.peers) {
    if (now - p.at > PEER_TTL_MS) continue;
    if (p.side === 'w' || p.side === 'b') continue;
    n++;
  }
  return S.me.side === null ? n + 1 : n;
}

function renderHintState() {
  el.hintMark.textContent = T.markBtn;
  el.hintMarkState.textContent = S.markMode
    ? T.markOn
    : S.markSquares.length
      ? `标注：${S.markSquares.join(' ')}`
      : '';
}

// ---------------------------------------------------------------------------
// 交互：三步落子
// ---------------------------------------------------------------------------

function onSquare(i) {
  if (S.markMode) {
    const name = E.squareName(i);
    S.markSquares = S.markSquares.includes(name)
      ? S.markSquares.filter((s) => s !== name)
      : [...S.markSquares, name].slice(-4);
    renderBoard();
    renderHintState();
    return;
  }

  if (isOver()) {
    hint(T.gameOver);
    return;
  }
  if (S.me.side === null) {
    hint(T.pickSide, true);
    return;
  }
  if (!canPlay()) {
    hint(turnSide() === S.me.side ? T.gameOver : T.notYourTurn, true);
    return;
  }

  const piece = S.pos.board[i];
  const mine = piece && (piece === piece.toUpperCase()) === (S.me.side === 'w');

  // 第三步：再点一次同一落点才算走
  if (S.preview !== null && i === S.preview) {
    commit(S.selected, i);
    return;
  }

  // 第二步：点合法落点 = 预演
  if (S.selected !== null) {
    const mv = legalTargets().find((m) => m.to === i);
    if (mv) {
      S.preview = i;
      const sq = E.squareName(i);
      hint(T.preview(sq));
      renderBoard();
      return;
    }
  }

  // 第一步：点自己的棋子
  if (mine) {
    S.selected = i;
    S.preview = null;
    const p = PIECE_NAME[piece.toLowerCase()];
    hint(T.selected(p, E.squareName(i)));
    renderBoard();
    return;
  }

  S.selected = null;
  S.preview = null;
  hint('');
  renderBoard();
}

function commit(from, to) {
  if (from === null) return;
  const candidates = E.legalMovesFrom(S.pos, from).filter((m) => m.to === to);
  if (!candidates.length) return;
  if (candidates.some((m) => m.promotion)) {
    S.pendingPromo = { from, to };
    showPromo();
    return;
  }
  applyMove(from, to, 'q');
}

function showPromo() {
  el.promo.hidden = false;
  el.promoChoices.replaceChildren(
    ...['q', 'r', 'b', 'n'].map((p) => {
      const b = document.createElement('button');
      b.type = 'button';
      b.textContent = GLYPH[p.toUpperCase()];
      b.addEventListener('click', () => {
        el.promo.hidden = true;
        const pending = S.pendingPromo;
        S.pendingPromo = null;
        if (pending) applyMove(pending.from, pending.to, p);
      });
      return b;
    }),
  );
}

function applyMove(from, to, promo) {
  const res = E.play(S.pos, from, to, promo);
  if (!res) return;
  const uci = `${E.squareName(from)}${E.squareName(to)}${res.move.promotion ?? ''}`;
  S.moves = [...S.moves, uci];
  syncPosition();
  S.selected = null;
  S.preview = null;
  S.flash = to;
  hint(T.moved(res.san));
  renderAll();
  save();
  void broadcast('moves', { moves: S.moves });
}

// ---------------------------------------------------------------------------
// 落座 / 认输 / 新局 / 导出 / 递话
// ---------------------------------------------------------------------------

function claim(side) {
  if (S.me.side !== null) return;
  const taken = S.sides[side];
  if (taken && taken !== S.me.name) {
    hint(`${sideLabel(side)}已经有人了`, true);
    return;
  }
  S.me.side = side;
  S.sides[side] = S.me.name || sideLabel(side);
  renderAll();
  save();
  void broadcast('claim', { side, by: S.sides[side] });
  void announce();
}

function resign() {
  if (!canPlay()) return;
  S.resigned = S.me.side;
  renderAll();
  save();
  void broadcast('resign', { side: S.me.side });
}

function newGame() {
  if (S.moves.length && !window.confirm(T.confirmNew)) return;
  S.moves = [];
  S.resigned = null;
  S.hints = [];
  S.selected = null;
  S.preview = null;
  S.notifiedResult = null;
  syncPosition();
  renderAll();
  save();
  void broadcast('new', {});
}

function pgnText() {
  const white = nameOf('w');
  const black = nameOf('b');
  const res = S.resigned ? (S.resigned === 'w' ? '0-1' : '1-0') : S.status === 'checkmate' ? (turnSide() === 'w' ? '0-1' : '1-0') : ['stalemate', 'draw-material', 'draw-fifty'].includes(S.status) ? '1/2-1/2' : '*';
  const day = new Date().toISOString().slice(0, 10).replace(/-/g, '.');
  return [
    `[Event "C-Chat 群聊对局"]`,
    `[Site "${S.chatName || S.gameId}"]`,
    `[Date "${day}"]`,
    `[White "${white}"]`,
    `[Black "${black}"]`,
    `[Result "${res}"]`,
    '',
    `${E.pgnMoves(S.pos)} ${res}`.trim(),
  ].join('\n');
}

async function copyPgn() {
  const text = pgnText();
  const r = await bridge.clipboard.set(text);
  if (r && r.ok) {
    note(T.copyOk);
    return;
  }
  // 宿主不给剪贴板就退回到「选中让用户自己复制」
  const ta = document.createElement('textarea');
  ta.value = text;
  ta.style.position = 'fixed';
  ta.style.opacity = '0';
  document.body.append(ta);
  ta.select();
  const ok = (() => {
    try {
      return document.execCommand('copy');
    } catch {
      return false;
    }
  })();
  ta.remove();
  note(ok ? T.copyOk : T.copyFail, !ok);
}

function sendHint() {
  const text = el.hintText.value.trim();
  if (!text) return;
  const to = el.hintTo.value === 'b' ? 'b' : 'w';
  const payload = { to, text: text.slice(0, 120), marks: S.markSquares.slice(0, 4) };
  S.hints.push({ by: S.me.name || '我', ...payload, at: Date.now() });
  S.hints = S.hints.slice(-MAX_HINTS);
  el.hintText.value = '';
  S.markSquares = [];
  S.markMode = false;
  renderHints();
  renderBoard();
  renderHintState();
  save();
  void broadcast('hint', payload);
}

function hint(text, warn = false) {
  el.hintline.textContent = text || '';
  el.hintline.classList.toggle('warn', warn);
}

function checkFinishNotice() {
  if (!isOver() || S.me.side === null) return;
  // 一局只播一条，而且只由「知道这盘已经结束」的那一方播：认输的人是输家，
  // 将死是赢家，和棋由白方播。旁观者不播。
  const draw = ['stalemate', 'draw-material', 'draw-fifty'].includes(S.status);
  const announcer =
    (S.resigned !== null && S.resigned === S.me.side) ||
    (S.status === 'checkmate' && S.me.side !== turnSide()) ||
    (draw && S.me.side === 'w');
  if (!announcer) return;

  const key = `${S.status}:${S.resigned ?? ''}:${S.moves.length}`;
  if (S.notifiedResult === key) return;
  S.notifiedResult = key;
  if (!bridge.has('chat')) return;
  const text = `${nameOf('w')} vs ${nameOf('b')}：${resultText()}`;
  void bridge.chat.send(text).then((r) => {
    if (r && r.ok === false) note(r.error || '');
  });
}

// ---------------------------------------------------------------------------
// 启动
// ---------------------------------------------------------------------------

function wire() {
  el.myname.addEventListener('input', () => {
    S.me.name = el.myname.value.trim().slice(0, 16);
    if (S.me.side && !S.sides[S.me.side]) S.sides[S.me.side] = S.me.name;
    void bridge.storage.set(KEY_NAME, S.me.name);
    renderPlayers();
    renderHeader();
  });
  el.claimW.addEventListener('click', () => claim('w'));
  el.claimB.addEventListener('click', () => claim('b'));
  el.resign.addEventListener('click', resign);
  el.newgame.addEventListener('click', newGame);
  el.copyPgn.addEventListener('click', () => void copyPgn());
  el.hintSend.addEventListener('click', sendHint);
  el.hintText.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') sendHint();
  });
  el.hintMark.addEventListener('click', () => {
    S.markMode = !S.markMode;
    renderHintState();
    renderBoard();
  });
  el.board.addEventListener('contextmenu', (e) => e.preventDefault());
}

async function boot() {
  buildBoard();
  wire();

  const ctx = await bridge.init;
  S.locale = ctx.locale && String(ctx.locale).startsWith('en') ? 'en' : 'zh';
  Object.assign(T, TEXT[S.locale]);
  S.gameId = ctx.chatId || 'local';
  S.chatName = ctx.chatName || '';

  el.boot.hidden = true;
  el.app.hidden = false;

  await load();
  syncPosition();
  S.me.name = S.me.name || '';
  renderAll();

  // 房间：宿主声明了 chess 这一间才连
  const rooms = Array.isArray(ctx.rooms) ? ctx.rooms.map((r) => (typeof r === 'string' ? r : r && r.id)) : [];
  if (rooms.includes(ROOM) && bridge.has('realtime')) {
    const joined = await bridge.net.join(ROOM);
    S.netOk = !!(joined && joined.ok);
    if (S.netOk) {
      await announce();
      window.setInterval(() => void announce(), HEARTBEAT_MS);
      bridge.onFrame(onFrame);
    } else {
      note(T.noNet, true);
    }
  } else {
    note(T.noNet, true);
  }
  if (!bridge.has('storage')) note(T.noStorage, true);
}

void boot();
