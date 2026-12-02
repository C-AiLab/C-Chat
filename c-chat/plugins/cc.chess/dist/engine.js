// 国际象棋规则引擎 — 纯函数，不碰 DOM，不碰桥。
//
// 棋盘是 64 格数组，索引 0 是 a8、63 是 h1（行优先，第 0 行是第 8 横线）。
// 棋子用 FEN 的字母：大写白、小写黑，空格为 null。
//
// 设计取舍：
//   * 走法一律给出 *合法* 走法（已经过己方王的安全检查），UI 不需要再判断；
//   * 状态不可变：applyMove 返回新状态，历史只在 history 里追加；
//   * 不做三次重复局面判定（跨帧同步时每台机器各记各的，容易不一致），
//     其余和棋条件（50 回合、子力不足、逼和）都做。

export const FILES = ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h'];
export const RANKS = ['8', '7', '6', '5', '4', '3', '2', '1'];

const WHITE = 'w';
const BLACK = 'b';

export const START_FEN = 'rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1';

/** 行/列 → 索引 */
export const idx = (r, c) => r * 8 + c;
export const rowOf = (i) => Math.floor(i / 8);
export const colOf = (i) => i % 8;
/** 索引 → 代数记法（"e4"） */
export const squareName = (i) => `${FILES[colOf(i)]}${RANKS[rowOf(i)]}`;
/** 代数记法 → 索引，非法返回 -1 */
export function squareIndex(name) {
  if (typeof name !== 'string' || name.length !== 2) return -1;
  const c = FILES.indexOf(name[0]);
  const r = RANKS.indexOf(name[1]);
  return c < 0 || r < 0 ? -1 : idx(r, c);
}

const isWhite = (p) => p !== null && p === p.toUpperCase();
const colorOf = (p) => (p === null ? null : isWhite(p) ? WHITE : BLACK);
const other = (c) => (c === WHITE ? BLACK : WHITE);

// ---------------------------------------------------------------------------
// FEN
// ---------------------------------------------------------------------------

export function fromFen(fen = START_FEN) {
  const [placement, turn, castling, ep, half, full] = fen.trim().split(/\s+/);
  const board = new Array(64).fill(null);
  let i = 0;
  for (const ch of placement) {
    if (ch === '/') continue;
    if (/\d/.test(ch)) {
      i += Number(ch);
    } else {
      board[i++] = ch;
    }
  }
  return {
    board,
    turn: turn === 'b' ? BLACK : WHITE,
    castling: {
      K: castling.includes('K'),
      Q: castling.includes('Q'),
      k: castling.includes('k'),
      q: castling.includes('q'),
    },
    ep: ep && ep !== '-' ? squareIndex(ep) : null,
    half: Number(half ?? 0),
    full: Number(full ?? 1),
    history: [],
  };
}

export function toFen(s) {
  const rows = [];
  for (let r = 0; r < 8; r++) {
    let line = '';
    let empty = 0;
    for (let c = 0; c < 8; c++) {
      const p = s.board[idx(r, c)];
      if (p === null) {
        empty++;
      } else {
        if (empty) line += empty;
        empty = 0;
        line += p;
      }
    }
    if (empty) line += empty;
    rows.push(line);
  }
  const rights =
    `${s.castling.K ? 'K' : ''}${s.castling.Q ? 'Q' : ''}` +
    `${s.castling.k ? 'k' : ''}${s.castling.q ? 'q' : ''}`;
  return [
    rows.join('/'),
    s.turn,
    rights || '-',
    s.ep === null ? '-' : squareName(s.ep),
    s.half,
    s.full,
  ].join(' ');
}

export const initial = () => fromFen(START_FEN);

// ---------------------------------------------------------------------------
// 走法生成
// ---------------------------------------------------------------------------

const KNIGHT = [
  [-2, -1], [-2, 1], [-1, -2], [-1, 2],
  [1, -2], [1, 2], [2, -1], [2, 1],
];
const BISHOP = [[-1, -1], [-1, 1], [1, -1], [1, 1]];
const ROOK_DIRS = [[-1, 0], [1, 0], [0, -1], [0, 1]];
const KING_DIRS = [...BISHOP, ...ROOK_DIRS];

const inside = (r, c) => r >= 0 && r < 8 && c >= 0 && c < 8;

/** 某一方的王所在格（找不到返回 -1，测试里用来发现坏局面） */
export function kingSquare(board, color) {
  const target = color === WHITE ? 'K' : 'k';
  for (let i = 0; i < 64; i++) if (board[i] === target) return i;
  return -1;
}

/** 某格是否被 `by` 方攻击 —— 只看子力走法，不递归 */
export function attacked(board, sq, by) {
  const r = rowOf(sq);
  const c = colOf(sq);
  const pawnDir = by === WHITE ? 1 : -1; // 白兵向上吃（行号减小）
  for (const dc of [-1, 1]) {
    const rr = r + pawnDir;
    const cc = c + dc;
    if (inside(rr, cc)) {
      const p = board[idx(rr, cc)];
      if (p !== null && colorOf(p) === by && p.toLowerCase() === 'p') return true;
    }
  }
  for (const [dr, dc] of KNIGHT) {
    const rr = r + dr;
    const cc = c + dc;
    if (!inside(rr, cc)) continue;
    const p = board[idx(rr, cc)];
    if (p !== null && colorOf(p) === by && p.toLowerCase() === 'n') return true;
  }
  for (const [dr, dc] of KING_DIRS) {
    const rr = r + dr;
    const cc = c + dc;
    if (!inside(rr, cc)) continue;
    const p = board[idx(rr, cc)];
    if (p !== null && colorOf(p) === by && p.toLowerCase() === 'k') return true;
  }
  for (const [dr, dc] of BISHOP) {
    let rr = r + dr;
    let cc = c + dc;
    while (inside(rr, cc)) {
      const p = board[idx(rr, cc)];
      if (p !== null) {
        if (colorOf(p) === by && (p.toLowerCase() === 'b' || p.toLowerCase() === 'q')) return true;
        break;
      }
      rr += dr;
      cc += dc;
    }
  }
  for (const [dr, dc] of ROOK_DIRS) {
    let rr = r + dr;
    let cc = c + dc;
    while (inside(rr, cc)) {
      const p = board[idx(rr, cc)];
      if (p !== null) {
        if (colorOf(p) === by && (p.toLowerCase() === 'r' || p.toLowerCase() === 'q')) return true;
        break;
      }
      rr += dr;
      cc += dc;
    }
  }
  return false;
}

export const inCheck = (s, color = s.turn) => attacked(s.board, kingSquare(s.board, color), other(color));

/** 伪合法走法（可能让己方王被将军），内部用 */
function pseudoMoves(s, from) {
  const p = s.board[from];
  if (p === null) return [];
  const color = colorOf(p);
  const type = p.toLowerCase();
  const r = rowOf(from);
  const c = colOf(from);
  const out = [];
  const push = (to, extra = {}) => out.push({ from, to, piece: p, ...extra });

  const slide = (dirs) => {
    for (const [dr, dc] of dirs) {
      let rr = r + dr;
      let cc = c + dc;
      while (inside(rr, cc)) {
        const to = idx(rr, cc);
        const q = s.board[to];
        if (q === null) push(to);
        else {
          if (colorOf(q) !== color) push(to, { capture: true });
          break;
        }
        rr += dr;
        cc += dc;
      }
    }
  };

  if (type === 'p') {
    const dir = color === WHITE ? -1 : 1;
    const startRow = color === WHITE ? 6 : 1;
    const promoRow = color === WHITE ? 0 : 7;
    const one = idx(r + dir, c);
    if (inside(r + dir, c) && s.board[one] === null) {
      if (r + dir === promoRow) {
        for (const q of ['q', 'r', 'b', 'n']) push(one, { promotion: q });
      } else {
        push(one);
        const two = idx(r + 2 * dir, c);
        if (r === startRow && s.board[two] === null) push(two, { double: true });
      }
    }
    for (const dc of [-1, 1]) {
      const rr = r + dir;
      const cc = c + dc;
      if (!inside(rr, cc)) continue;
      const to = idx(rr, cc);
      const q = s.board[to];
      if (q !== null && colorOf(q) !== color) {
        if (rr === promoRow) {
          for (const promo of ['q', 'r', 'b', 'n']) push(to, { capture: true, promotion: promo });
        } else {
          push(to, { capture: true });
        }
      } else if (q === null && to === s.ep) {
        push(to, { capture: true, enPassant: true });
      }
    }
  } else if (type === 'n') {
    for (const [dr, dc] of KNIGHT) {
      const rr = r + dr;
      const cc = c + dc;
      if (!inside(rr, cc)) continue;
      const to = idx(rr, cc);
      const q = s.board[to];
      if (q === null) push(to);
      else if (colorOf(q) !== color) push(to, { capture: true });
    }
  } else if (type === 'b') {
    slide(BISHOP);
  } else if (type === 'r') {
    slide(ROOK_DIRS);
  } else if (type === 'q') {
    slide([...BISHOP, ...ROOK_DIRS]);
  } else if (type === 'k') {
    for (const [dr, dc] of KING_DIRS) {
      const rr = r + dr;
      const cc = c + dc;
      if (!inside(rr, cc)) continue;
      const to = idx(rr, cc);
      const q = s.board[to];
      if (q === null) push(to);
      else if (colorOf(q) !== color) push(to, { capture: true });
    }
    // 王车易位：权利、空格、王的起点/过路/落点都不受攻击
    const homeRow = color === WHITE ? 7 : 0;
    const kingHome = idx(homeRow, 4);
    if (from === kingHome && !attacked(s.board, kingHome, other(color))) {
      const kSide = color === WHITE ? s.castling.K : s.castling.k;
      const qSide = color === WHITE ? s.castling.Q : s.castling.q;
      const rook = color === WHITE ? 'R' : 'r';
      if (
        kSide &&
        s.board[idx(homeRow, 7)] === rook &&
        s.board[idx(homeRow, 5)] === null &&
        s.board[idx(homeRow, 6)] === null &&
        !attacked(s.board, idx(homeRow, 5), other(color)) &&
        !attacked(s.board, idx(homeRow, 6), other(color))
      ) {
        push(idx(homeRow, 6), { castle: 'k' });
      }
      if (
        qSide &&
        s.board[idx(homeRow, 0)] === rook &&
        s.board[idx(homeRow, 1)] === null &&
        s.board[idx(homeRow, 2)] === null &&
        s.board[idx(homeRow, 3)] === null &&
        !attacked(s.board, idx(homeRow, 3), other(color)) &&
        !attacked(s.board, idx(homeRow, 2), other(color))
      ) {
        push(idx(homeRow, 2), { castle: 'q' });
      }
    }
  }
  return out;
}

/** 执行一步（不做合法性复核，内部用） */
function move(s, mv) {
  const board = s.board.slice();
  const color = colorOf(board[mv.from]);
  const type = board[mv.from].toLowerCase();
  board[mv.from] = null;

  if (mv.enPassant) {
    const capRow = rowOf(mv.to) + (color === WHITE ? 1 : -1);
    board[idx(capRow, colOf(mv.to))] = null;
  }
  board[mv.to] = mv.promotion
    ? (color === WHITE ? mv.promotion.toUpperCase() : mv.promotion)
    : mv.piece;

  if (mv.castle === 'k') {
    const home = color === WHITE ? 7 : 0;
    board[idx(home, 5)] = board[idx(home, 7)];
    board[idx(home, 7)] = null;
  } else if (mv.castle === 'q') {
    const home = color === WHITE ? 7 : 0;
    board[idx(home, 3)] = board[idx(home, 0)];
    board[idx(home, 0)] = null;
  }

  const castling = { ...s.castling };
  if (type === 'k') {
    if (color === WHITE) {
      castling.K = false;
      castling.Q = false;
    } else {
      castling.k = false;
      castling.q = false;
    }
  }
  if (type === 'r') {
    if (mv.from === idx(7, 0)) castling.Q = false;
    if (mv.from === idx(7, 7)) castling.K = false;
    if (mv.from === idx(0, 0)) castling.q = false;
    if (mv.from === idx(0, 7)) castling.k = false;
  }
  // 车被吃，对应易位权消失
  if (mv.to === idx(7, 0)) castling.Q = false;
  if (mv.to === idx(7, 7)) castling.K = false;
  if (mv.to === idx(0, 0)) castling.q = false;
  if (mv.to === idx(0, 7)) castling.k = false;

  const capture = mv.capture === true;
  return {
    board,
    turn: other(color),
    castling,
    ep: mv.double ? idx((rowOf(mv.from) + rowOf(mv.to)) / 2, colOf(mv.from)) : null,
    half: type === 'p' || capture ? 0 : s.half + 1,
    full: color === BLACK ? s.full + 1 : s.full,
    history: s.history,
  };
}

/** 该走法会不会把己方王留在被将军状态 */
function leavesKingSafe(s, mv) {
  const after = move(s, mv);
  const color = colorOf(s.board[mv.from]);
  return !attacked(after.board, kingSquare(after.board, color), other(color));
}

/** 某一格的全部合法走法 */
export function legalMovesFrom(s, from) {
  const p = s.board[from];
  if (p === null || colorOf(p) !== s.turn) return [];
  return pseudoMoves(s, from).filter((mv) => leavesKingSafe(s, mv));
}

/** 当前走棋方的全部合法走法 */
export function allLegalMoves(s) {
  const out = [];
  for (let i = 0; i < 64; i++) {
    if (s.board[i] !== null && colorOf(s.board[i]) === s.turn) out.push(...legalMovesFrom(s, i));
  }
  return out;
}

// ---------------------------------------------------------------------------
// 记谱
// ---------------------------------------------------------------------------

function sanOf(s, mv) {
  const p = s.board[mv.from];
  const type = p.toLowerCase();
  const color = colorOf(p);
  const after = move(s, mv);
  const suffix = attacked(after.board, kingSquare(after.board, after.turn), color)
    ? allLegalMoves(after).length === 0
      ? '#'
      : '+'
    : '';

  if (mv.castle === 'k') return `O-O${suffix}`;
  if (mv.castle === 'q') return `O-O-O${suffix}`;

  if (type === 'p') {
    const base = mv.capture
      ? `${FILES[colOf(mv.from)]}x${squareName(mv.to)}`
      : squareName(mv.to);
    return `${base}${mv.promotion ? `=${mv.promotion.toUpperCase()}` : ''}${suffix}`;
  }

  // 同型棋子能走到同一格时补行列消歧
  const rivals = [];
  for (let i = 0; i < 64; i++) {
    if (i === mv.from) continue;
    const q = s.board[i];
    if (q === null || q !== (color === WHITE ? p.toUpperCase() : p.toLowerCase())) continue;
    if (legalMovesFrom({ ...s, turn: color }, i).some((m) => m.to === mv.to)) rivals.push(i);
  }
  let disamb = '';
  if (rivals.length) {
    const sameFile = rivals.some((i) => colOf(i) === colOf(mv.from));
    const sameRank = rivals.some((i) => rowOf(i) === rowOf(mv.from));
    if (!sameFile) disamb = FILES[colOf(mv.from)];
    else if (!sameRank) disamb = RANKS[rowOf(mv.from)];
    else disamb = squareName(mv.from);
  }
  return `${type.toUpperCase()}${disamb}${mv.capture ? 'x' : ''}${squareName(mv.to)}${suffix}`;
}

/** 走一步；返回 { state, move, san } 或 null（非法） */
export function play(s, from, to, promotion = 'q') {
  const candidates = legalMovesFrom(s, from).filter((m) => m.to === to);
  if (!candidates.length) return null;
  const mv = candidates.find((m) => (m.promotion ?? 'q') === promotion) ?? candidates[0];
  const san = sanOf(s, mv);
  const next = move(s, mv);
  next.history = [...s.history, { san, from, to, promotion: mv.promotion ?? null }];
  return { state: next, move: mv, san };
}

export function sanList(s) {
  return s.history.map((h) => h.san);
}

/** 标准 PGN 走子文本：1. e4 e5 2. Nf3 … */
export function pgnMoves(s) {
  const sans = sanList(s);
  const parts = [];
  for (let i = 0; i < sans.length; i += 2) {
    const n = i / 2 + 1;
    parts.push(`${n}. ${sans[i]}${sans[i + 1] ? ` ${sans[i + 1]}` : ''}`);
  }
  return parts.join(' ');
}

// ---------------------------------------------------------------------------
// 局面判定
// ---------------------------------------------------------------------------

function insufficientMaterial(board) {
  const pieces = board.filter((p) => p !== null);
  if (pieces.length > 4) return false;
  const minor = pieces.filter((p) => 'nb'.includes(p.toLowerCase()));
  if (pieces.length === 2) return true; // 王对王
  if (pieces.length === 3 && minor.length === 1) return true; // 王+轻子
  if (pieces.length === 4 && minor.length === 2) {
    // 王+象 对 王+象，且两象同色格
    const squares = [];
    board.forEach((p, i) => {
      if (p !== null && 'b'.includes(p.toLowerCase())) squares.push(i);
    });
    if (squares.length === 2) {
      const shade = (i) => (rowOf(i) + colOf(i)) % 2;
      return shade(squares[0]) === shade(squares[1]);
    }
  }
  return false;
}

/**
 * 'playing' | 'check' | 'checkmate' | 'stalemate' | 'draw-material' | 'draw-fifty'
 */
export function status(s) {
  const moves = allLegalMoves(s);
  const checked = inCheck(s, s.turn);
  if (moves.length === 0) return checked ? 'checkmate' : 'stalemate';
  if (s.half >= 100) return 'draw-fifty';
  if (insufficientMaterial(s.board)) return 'draw-material';
  return checked ? 'check' : 'playing';
}

export const outcomeOf = (st) =>
  ({
    checkmate: 'checkmate',
    stalemate: 'stalemate',
    'draw-material': 'draw',
    'draw-fifty': 'draw',
  })[st] ?? null;
