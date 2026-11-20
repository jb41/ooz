"""Plays bot A against bot B the way the hidden judge does: random two-move openings, each played from both sides,
500 ms per move, a crash / illegal move / timeout loses. Prints A's score (wins + draws / 2) / games.

    python3 referee.py bot.py bots/minimax2_bot.py          # 6 openings x 2 sides = 12 games
    python3 referee.py bot.py bots/greedy_bot.py --openings 10
    python3 referee.py bot.py bots/minimax2_bot.py --openings 1 --show   # watch the boards
"""
import argparse
import json
import random
import subprocess
import sys
import time

from game import COLS, drop, full, new_board, show, winner


def ask(bot, board, player, moves, time_ms):
    state = json.dumps({"board": board, "you": player, "moves": moves, "time_ms": time_ms})
    t0 = time.time()
    try:
        r = subprocess.run([sys.executable, bot], input=state, capture_output=True, text=True, timeout=time_ms / 1000 + 0.3)
    except subprocess.TimeoutExpired:
        return None, "timeout"
    if r.returncode != 0:
        return None, "crash: " + r.stderr.strip()[-300:]
    try:
        return int(r.stdout.strip().split()[0]), f"{(time.time() - t0) * 1000:.0f} ms"
    except (ValueError, IndexError):
        return None, f"bad output {r.stdout.strip()[:40]!r}"


def play(bots, opening, time_ms, show_board=False):
    """bots = {1: first player's file, 2: second's}. Returns (winner 0/1/2, moves, reason)."""
    board, moves, player = new_board(), [], 1
    for c in opening:
        drop(board, c, player)
        moves.append(c)
        player = 3 - player
    while True:
        col, note = ask(bots[player], board, player, moves, time_ms)
        if col is None:
            return 3 - player, moves, f"player {player} {note}"
        try:
            drop(board, col, player)
        except ValueError:
            return 3 - player, moves, f"player {player} illegal move {col}"
        moves.append(col)
        if show_board:
            print(f"player {player} -> {col} ({note})\n{show(board)}\n")
        if winner(board):
            return player, moves, "four in a row"
        if full(board):
            return 0, moves, "draw"
        player = 3 - player


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("a")
    ap.add_argument("b")
    ap.add_argument("--openings", type=int, default=6)
    ap.add_argument("--seed", type=int, default=7)
    ap.add_argument("--time-ms", type=int, default=500)
    ap.add_argument("--show", action="store_true")
    a = ap.parse_args()
    rng = random.Random(a.seed)
    pts, games = 0.0, 0
    for i in range(a.openings):
        opening = [rng.randrange(COLS), rng.randrange(COLS)]
        for a_side in (1, 2):
            bots = {a_side: a.a, 3 - a_side: a.b}
            w, moves, reason = play(bots, opening, a.time_ms, a.show)
            games += 1
            if w == a_side:
                pts += 1
                res = "A wins"
            elif w == 0:
                pts += 0.5
                res = "draw"
            else:
                res = "B wins"
            side = "X, first" if a_side == 1 else "O, second"
            print(f"opening {opening} A={a.a} ({side}): {res} in {len(moves)} moves ({reason})  moves {' '.join(map(str, moves))}")
    print(f"\nscore of {a.a}: {pts / games:.3f}  ({pts} of {games})")


if __name__ == "__main__":
    main()
