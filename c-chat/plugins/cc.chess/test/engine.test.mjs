// 引擎的单元测试：先证明规则对，再谈界面。
// 运行：node --test plugins/cc.chess/test/
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  initial,
  fromFen,
  toFen,
  play,
  allLegalMoves,
  status,
  squareIndex,
  squareName,
  pgnMoves,
  legalMovesFrom,
  inCheck,
} from '../dist/engine.js';

/** "e2e4" 这样的一串走法直接走完 */
function sequence(s, moves) {
  let cur = s;
  for (const uci of moves) {
    const from = squareIndex(uci.slice(0, 2));
    const to = squareIndex(uci.slice(2, 4));
    const promo = uci.length > 4 ? uci[4] : 'q';
    const res = play(cur, from, to, promo);
    assert.ok(res, `illegal move ${uci} at ${toFen(cur)}`);
    cur = res.state;
  }
  return cur;
}

test('initial position has 20 legal moves and the canonical FEN round-trips', () => {
  const s = initial();
  assert.equal(allLegalMoves(s).length, 20);
  assert.equal(toFen(s), 'rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1');
});

test('perft: 400 nodes at depth 2 and 8902 at depth 3', () => {
  const count = (s, depth) => {
    const moves = allLegalMoves(s);
    if (depth === 1) return moves.length;
    let total = 0;
    for (const mv of moves) {
      const r = play(s, mv.from, mv.to, mv.promotion ?? 'q');
      total += count(r.state, depth - 1);
    }
    return total;
  };
  const s = initial();
  assert.equal(count(s, 2), 400);
  assert.equal(count(s, 3), 8902);
});

test('an opening is recorded in SAN and PGN', () => {
  const s = sequence(initial(), ['e2e4', 'e7e5', 'g1f3', 'b8c6', 'f1b5', 'a7a6']);
  assert.equal(pgnMoves(s), '1. e4 e5 2. Nf3 Nc6 3. Bb5 a6');
});

test("fool's mate is checkmate for black", () => {
  const s = sequence(initial(), ['f2f3', 'e7e5', 'g2g4', 'd8h4']);
  assert.equal(status(s), 'checkmate');
  assert.equal(s.history.at(-1).san, 'Qh4#');
});

test('castling moves both king and rook and needs the rights', () => {
  const s = fromFen('r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1');
  const res = play(s, squareIndex('e1'), squareIndex('g1'));
  assert.equal(res.san, 'O-O');
  assert.equal(res.state.board[squareIndex('f1')], 'R');
  assert.equal(res.state.board[squareIndex('g1')], 'K');
  assert.equal(res.state.board[squareIndex('h1')], null);

  // 被将军时不能易位
  const checked = fromFen('r3k2r/8/8/8/8/8/6q1/R3K2R w KQkq - 0 1');
  assert.equal(legalMovesFrom(checked, squareIndex('e1')).some((m) => m.castle === 'k'), false);
});

test('en passant captures the pawn that just jumped', () => {
  const s = sequence(initial(), ['e2e4', 'a7a6', 'e4e5', 'd7d5']);
  const res = play(s, squareIndex('e5'), squareIndex('d6'));
  assert.equal(res.san, 'exd6');
  assert.equal(res.state.board[squareIndex('d5')], null);
  assert.equal(res.state.board[squareIndex('d6')], 'P');
});

test('promotion turns the pawn into the chosen piece', () => {
  const s = fromFen('8/P7/8/8/8/8/8/K6k w - - 0 1');
  const res = play(s, squareIndex('a7'), squareIndex('a8'), 'n');
  assert.equal(res.san, 'a8=N');
  assert.equal(res.state.board[squareIndex('a8')], 'N');
});

test('stalemate is not checkmate', () => {
  const s = fromFen('7k/5Q2/6K1/8/8/8/8/8 b - - 0 1');
  assert.equal(inCheck(s), false);
  assert.equal(status(s), 'stalemate');
});

test('two knights reaching the same square are disambiguated', () => {
  const s = fromFen('4k3/8/8/8/8/8/8/1N1NK3 w - - 0 1');
  assert.equal(play(s, squareIndex('b1'), squareIndex('c3')).san, 'Nbc3');
  assert.equal(play(s, squareIndex('d1'), squareIndex('c3')).san, 'Ndc3');
});

test('a move that exposes the king is not legal', () => {
  const s = fromFen('4k3/8/8/8/8/4P3/8/4K2r w - - 0 1');
  assert.equal(legalMovesFrom(s, squareIndex('e3')).length, 0);
  assert.equal(squareName(0), 'a8');
});
