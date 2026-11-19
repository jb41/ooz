"""Plays a random legal column."""
import json
import random
import sys

board = json.load(sys.stdin)["board"]
print(random.choice([c for c in range(7) if board[0][c] == 0]))
