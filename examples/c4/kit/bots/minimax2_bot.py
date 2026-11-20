"""Sparring partner: minimax two moves deep with alpha-beta and a window-count evaluation.
The hidden judge plays this exact bot as one of its three opponents; the strongest one searches deeper."""
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from game import COLS, ROWS, drop, full, winner  # noqa: E402

ORDER = [3, 2, 4, 1, 5, 0, 6]


def evaluate(board, me):
    them, s = 3 - me, 0
    for r in range(ROWS):
        for c in range(COLS):
            for dr, dc in ((0, 1), (1, 0), (1, 1), (1, -1)):
                rr, cc = r + 3 * dr, c + 3 * dc
                if 0 <= rr < ROWS and 0 <= cc < COLS:
                    w = [board[r + i * dr][c + i * dc] for i in range(4)]
                    m, t = w.count(me), w.count(them)
                    if m and t:
                        continue
                    s += {0: 0, 1: 1, 2: 4, 3: 16}.get(m, 0) - {0: 0, 1: 1, 2: 4, 3: 20}.get(t, 0)
    return s + 3 * sum(1 for r in range(ROWS) if board[r][3] == me)


def minimax(board, depth, player, me, alpha, beta):
    w = winner(board)
    if w:
        return (10_000 + depth) if w == me else -(10_000 + depth)
    if full(board) or depth == 0:
        return evaluate(board, me)
    best = -10**9 if player == me else 10**9
    for c in [c for c in ORDER if board[0][c] == 0]:
        b = [row[:] for row in board]
        drop(b, c, player)
        v = minimax(b, depth - 1, 3 - player, me, alpha, beta)
        if player == me:
            best, alpha = max(best, v), max(alpha, v)
        else:
            best, beta = min(best, v), min(beta, v)
        if alpha >= beta:
            break
    return best


state = json.load(sys.stdin)
board, me = state["board"], state["you"]
legal = [c for c in ORDER if board[0][c] == 0]
scores = {}
for c in legal:
    b = [row[:] for row in board]
    drop(b, c, me)
    scores[c] = minimax(b, 1, 3 - me, me, -10**9, 10**9)
print(max(legal, key=lambda c: (scores[c], -ORDER.index(c))))
