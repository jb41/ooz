"""Hidden judge for the Connect Four task. Never given to agents.

    python3 judge.py /work/c4/bot.py

Plays the bot against three reference opponents that live in this process: greedy (the same as the visible
greedy_bot), minimax depth 2 and minimax depth 4 (alpha-beta, a window-count evaluation). Every opponent plays the
same 6 two-move openings from both sides: 36 games. The bot runs once per move with 500 ms; an illegal move, a crash
or a timeout loses that game. Score per opponent = (wins + draws / 2) / games; the final score weighs them
0.2 / 0.3 / 0.5, so beating only the greedy bot gives about 0.2.

stdout: one line per opponent, then the JSON verdict. stderr: one JSON line per game (for replays).
"""
import json
import random
import subprocess
import sys
import time

sys.path.insert(0, "/judge")
from game import COLS, ROWS, drop, full, legal_moves, new_board, winner  # noqa: E402

TIME_MS = 500
ORDER = [3, 2, 4, 1, 5, 0, 6]
OPPONENTS = [("greedy", 0, 0.2), ("minimax-2", 2, 0.3), ("minimax-4", 4, 0.5)]


def window_score(board, me):
    them = 3 - me
    s = 0
    lines = []
    for r in range(ROWS):
        for c in range(COLS):
            for dr, dc in ((0, 1), (1, 0), (1, 1), (1, -1)):
                rr, cc = r + 3 * dr, c + 3 * dc
                if 0 <= rr < ROWS and 0 <= cc < COLS:
                    lines.append([board[r + i * dr][c + i * dc] for i in range(4)])
    for w in lines:
        m, t = w.count(me), w.count(them)
        if m and t:
            continue
        s += {0: 0, 1: 1, 2: 4, 3: 16}.get(m, 0) - {0: 0, 1: 1, 2: 4, 3: 20}.get(t, 0)
    s += 3 * sum(1 for r in range(ROWS) if board[r][3] == me)
    return s


def minimax(board, depth, player, me, alpha, beta):
    w = winner(board)
    if w:
        return (10_000 + depth) if w == me else -(10_000 + depth)
    if full(board) or depth == 0:
        return window_score(board, me)
    best = -10**9 if player == me else 10**9
    for c in [c for c in ORDER if board[0][c] == 0]:
        b = [row[:] for row in board]
        drop(b, c, player)
        v = minimax(b, depth - 1, 3 - player, me, alpha, beta)
        if player == me:
            best = max(best, v)
            alpha = max(alpha, v)
        else:
            best = min(best, v)
            beta = min(beta, v)
        if alpha >= beta:
            break
    return best


def ref_move(board, me, depth):
    legal = [c for c in ORDER if board[0][c] == 0]
    if depth == 0:  # greedy: win, block, center
        for who in (me, 3 - me):
            for c in legal:
                b = [row[:] for row in board]
                drop(b, c, who)
                if winner(b) == who:
                    return c
        return legal[0]
    best, best_v = legal[0], -10**9
    for c in legal:
        b = [row[:] for row in board]
        drop(b, c, me)
        v = minimax(b, depth - 1, 3 - me, me, -10**9, 10**9)
        if v > best_v:
            best, best_v = c, v
    return best


def bot_move(bot, board, me, moves):
    state = json.dumps({"board": board, "you": me, "moves": moves, "time_ms": TIME_MS})
    try:
        r = subprocess.run([sys.executable, bot], input=state, capture_output=True, text=True, timeout=TIME_MS / 1000 + 0.3)
    except subprocess.TimeoutExpired:
        return None, "timeout"
    if r.returncode != 0:
        return None, "crash"
    try:
        return int(r.stdout.strip().split()[0]), None
    except (ValueError, IndexError):
        return None, "bad output"


def play(bot, depth, opening, bot_side):
    board, moves = new_board(), []
    player = 1
    for c in opening:
        drop(board, c, player)
        moves.append(c)
        player = 3 - player
    while True:
        if player == bot_side:
            col, err = bot_move(bot, board, player, moves)
            if col is None:
                return 3 - bot_side, moves, err
            try:
                drop(board, col, player)
            except ValueError:
                return 3 - bot_side, moves, "illegal move"
        else:
            col = ref_move(board, player, depth)
            drop(board, col, player)
        moves.append(col)
        if winner(board):
            return player, moves, "four in a row"
        if full(board):
            return 0, moves, "draw"
        player = 3 - player


def main():
    bot = sys.argv[1] if len(sys.argv) > 1 else "/work/c4/bot.py"
    rng = random.Random(2026)
    openings = [[rng.randrange(COLS), rng.randrange(COLS)] for _ in range(6)]
    t0 = time.time()
    total, result = 0.0, {}
    for name, depth, weight in OPPONENTS:
        pts, n, wins, draws, errors = 0.0, 0, 0, 0, {}
        for opening in openings:
            for side in (1, 2):
                w, moves, reason = play(bot, depth, opening, side)
                n += 1
                if w == side:
                    pts += 1
                    wins += 1
                elif w == 0:
                    pts += 0.5
                    draws += 1
                if reason in ("timeout", "crash", "bad output", "illegal move"):
                    errors[reason] = errors.get(reason, 0) + 1
                print(json.dumps({"opponent": name, "bot_side": side, "opening": opening, "moves": moves,
                                  "winner": "bot" if w == side else ("draw" if w == 0 else name), "reason": reason}),
                      file=sys.stderr)
        s = pts / n
        total += weight * s
        result[name] = round(s, 3)
        print(f"vs {name:<10} {wins} wins, {draws} draws, {n - wins - draws} losses of {n}"
              + (f"  ({', '.join(f'{k} {v}' for k, v in errors.items())})" if errors else ""))
    print(json.dumps({"score": round(total, 4), **{f"vs_{k}": v for k, v in result.items()}, "seconds": round(time.time() - t0)}))


if __name__ == "__main__":
    main()
