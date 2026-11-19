"""Plays bots against each other, like the hidden judge does. Each bot is a Python file run once per move.

    python3 referee.py bot.py bots/greedy_bot.py              # 10 games, sides swapped every game
    python3 referee.py bot.py bots/greedy_bot.py --games 2 --show
"""
import argparse
import json
import subprocess
import sys
import time

from game import drop, full, new_board, show, winner


def ask(bot, board, player, moves, time_ms):
    state = json.dumps({"board": board, "you": player, "moves": moves, "time_ms": time_ms})
    t0 = time.time()
    try:
        r = subprocess.run([sys.executable, bot], input=state, capture_output=True, text=True, timeout=time_ms / 1000 + 0.3)
    except subprocess.TimeoutExpired:
        return None, "timeout"
    if r.returncode != 0:
        return None, "crash: " + r.stderr.strip()[-200:]
    try:
        return int(r.stdout.strip().split()[0]), f"{(time.time() - t0) * 1000:.0f} ms"
    except (ValueError, IndexError):
        return None, f"bad output {r.stdout.strip()[:40]!r}"


def play(bot1, bot2, time_ms, show_board=False):
    """bot1 moves first. Returns (winner 0/1/2, moves, reason)."""
    board, moves = new_board(), []
    bots = {1: bot1, 2: bot2}
    player = 1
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
    ap.add_argument("--games", type=int, default=10)
    ap.add_argument("--time-ms", type=int, default=500)
    ap.add_argument("--show", action="store_true")
    a = ap.parse_args()
    score = {a.a: 0.0, a.b: 0.0}
    for g in range(a.games):
        first, second = (a.a, a.b) if g % 2 == 0 else (a.b, a.a)
        w, moves, reason = play(first, second, a.time_ms, a.show)
        res = "draw" if w == 0 else (first if w == 1 else second)
        if w == 0:
            score[a.a] += 0.5
            score[a.b] += 0.5
        else:
            score[res] += 1
        print(f"game {g + 1}: {first} (X) vs {second} (O): {'draw' if w == 0 else res + ' wins'} in {len(moves)} moves ({reason})")
    print(f"\n{a.a}: {score[a.a]}  {a.b}: {score[a.b]}  of {a.games}")


if __name__ == "__main__":
    main()
