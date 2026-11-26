"""Plays bot A against bot B the way the hidden judge does: two-move openings, each played from both sides, 500 ms per
move, a crash / illegal move / timeout loses. Games run side by side, one per core. Prints A's score (wins + draws /
2) / games, with its noise: one standard error over the openings. Two bots closer than about twice the noise are not
told apart; play more openings to see a smaller difference.

    python3 referee.py bot.py bots/minimax2_bot.py              # 8 openings x 2 sides = 16 games
    python3 referee.py bot.py bots/minimax2_bot.py --openings 20 > ref.txt 2>&1 &   # a bigger sample, in the background
    python3 referee.py bot.py bots/greedy_bot.py --seed 3       # other openings
    python3 referee.py bot.py bots/minimax2_bot.py --openings 1 --show   # watch the boards

The openings are drawn from all 49 two-move openings, as the judge's are (it plays its own 16).
"""
import argparse
import json
import math
import os
import random
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor, as_completed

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
    ap.add_argument("--openings", type=int, default=8, help="openings to play, each from both sides (at most 49)")
    ap.add_argument("--seed", type=int, default=7, help="which openings")
    ap.add_argument("--time-ms", type=int, default=500)
    ap.add_argument("--jobs", type=int, default=os.cpu_count() or 1, help="games at once (default: one per core)")
    ap.add_argument("--show", action="store_true", help="print every board (plays one game at a time)")
    a = ap.parse_args()
    openings = random.Random(a.seed).sample([[x, y] for x in range(COLS) for y in range(COLS)], min(a.openings, 49))
    games = [(o, side) for o in openings for side in (1, 2)]
    t0 = time.time()
    pts, done = 0.0, 0

    def one(g):
        opening, a_side = g
        return g, play({a_side: a.a, 3 - a_side: a.b}, opening, a.time_ms, a.show)

    with ThreadPoolExecutor(max_workers=1 if a.show else max(1, a.jobs)) as ex:
        for f in as_completed([ex.submit(one, g) for g in games]):
            (opening, a_side), (w, moves, reason) = f.result()
            done += 1
            if w == a_side:
                pts += 1
                res = "A wins"
            elif w == 0:
                pts += 0.5
                res = "draw"
            else:
                res = "B wins"
            side = "X, first" if a_side == 1 else "O, second"
            print(f"opening {opening} A={a.a} ({side}): {res} in {len(moves)} moves ({reason})  "
                  f"moves {' '.join(map(str, moves))}", flush=True)
    p = pts / done
    noise = math.sqrt(p * (1 - p) / done)
    print(f"\nscore of {a.a}: {p:.3f} ± {noise:.3f}  ({pts} of {done} games, {time.time() - t0:.0f} s)")


if __name__ == "__main__":
    main()
