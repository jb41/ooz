"""Wins if it can, blocks an immediate loss, else prefers the center. One move deep."""
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from game import drop, legal_moves, winner  # noqa: E402

state = json.load(sys.stdin)
board, me = state["board"], state["you"]
them = 3 - me
legal = legal_moves(board)


def wins(player, col):
    b = [row[:] for row in board]
    drop(b, col, player)
    return winner(b) == player


for col in legal:
    if wins(me, col):
        print(col)
        sys.exit()
for col in legal:
    if wins(them, col):
        print(col)
        sys.exit()
print(min(legal, key=lambda c: abs(c - 3)))
